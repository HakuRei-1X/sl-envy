//! The online lyric checker: guesses the song from its tags or file name,
//! looks it up on LRCLIB (a free lyrics database with a public API), and
//! lines the published words up with the transcript, so each transcript
//! line can take the published spelling while keeping its own timing.
//! Everything works without a connection except the lookup itself.
use crate::model::Project;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Query { pub artist: String, pub title: String }

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Candidate {
    pub id: u64,
    #[serde(rename(deserialize = "trackName"))] pub title: String,
    #[serde(rename(deserialize = "artistName"))] pub artist: String,
    #[serde(default, rename(deserialize = "albumName"))] pub album: Option<String>,
    #[serde(default)] pub duration: Option<f64>,
    #[serde(default, rename(deserialize = "plainLyrics"))] pub plain: Option<String>,
    #[serde(default, rename(deserialize = "syncedLyrics"))] pub synced: Option<String>,
    #[serde(default)] pub instrumental: bool,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Correction { pub index: usize, pub before: String, pub after: String }

#[derive(Serialize, Debug)]
pub struct Check {
    pub corrections: Vec<Correction>,
    /// Share of transcript words found in the published lyrics (0–1).
    pub match_ratio: f64,
}

/// The song's artist and title from its tags, else from a file name such
/// as "Artist - Title (Official Audio).mp3".
pub fn guess(project: &Project) -> Query {
    let source = project.song.clone()
        .or_else(|| project.audio_tracks.first().map(|t| t.path.clone()))
        .or_else(|| project.clips.iter().find(|c| c.has_audio).map(|c| c.path.clone()));
    let Some(path) = source else { return Query::default() };
    let tags = read_tags(&path);
    if !tags.title.is_empty() { return tags; }
    from_file_name(&path)
}

fn read_tags(path: &Path) -> Query {
    let Ok(out) = crate::media::background_ffmpeg().args(["-hide_banner", "-i"]).arg(path).output() else { return Query::default() };
    parse_tags(&String::from_utf8_lossy(&out.stderr))
}

fn parse_tags(header: &str) -> Query {
    let mut q = Query::default();
    for line in header.lines() {
        if line.trim_start().starts_with("Stream #") { break; }
        let Some((key, value)) = line.split_once(':') else { continue };
        let value = value.trim().to_owned();
        match key.trim().to_lowercase().as_str() {
            "title" if q.title.is_empty() => q.title = value,
            "artist" | "album_artist" if q.artist.is_empty() => q.artist = value,
            _ => {}
        }
    }
    q
}

fn from_file_name(path: &Path) -> Query {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    // Drop bracketed extras like (Official Video) [Lyrics] and separators.
    let mut clean = String::new();
    let mut depth = 0;
    for c in stem.chars() {
        match c { '(' | '[' | '{' => depth += 1, ')' | ']' | '}' => depth = (depth - 1).max(0), c if depth == 0 => clean.push(c), _ => {} }
    }
    let clean = clean.replace('_', " ");
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    match clean.split_once(" - ").or_else(|| clean.split_once(" – ")) {
        Some((artist, title)) => Query { artist: artist.trim().into(), title: title.trim().into() },
        None => Query { artist: String::new(), title: clean },
    }
}

fn curl() -> std::process::Command {
    crate::media::background_command(if cfg!(windows) { "curl.exe" } else { "curl" })
}

/// Searches LRCLIB. Needs a connection; says so plainly when there is none.
pub fn search(query: &str) -> Result<Vec<Candidate>, String> {
    let query = query.trim();
    if query.is_empty() { return Err("Type a song title to search.".into()); }
    let out = curl()
        .args(["-sS", "--max-time", "20", "--fail", "-G", "-H", "User-Agent: Sl-Envy/0.9 (video editor)"])
        .arg("--data-urlencode").arg(format!("q={query}"))
        .arg("https://lrclib.net/api/search")
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("Could not start the lyric search: {e}"))?;
    if !out.status.success() {
        return Err("Couldn't reach the lyrics database. Check your connection; your transcript is unchanged.".into());
    }
    let mut found: Vec<Candidate> = serde_json::from_slice(&out.stdout)
        .map_err(|_| "The lyrics database sent an answer I couldn't read.".to_string())?;
    found.retain(|c| !c.instrumental && c.plain.as_deref().or(c.synced.as_deref()).is_some_and(|t| !t.trim().is_empty()));
    found.truncate(12);
    Ok(found)
}

/// Picks the likeliest match: closest length to the song, then title.
pub fn best(found: &[Candidate], query: &Query, song_seconds: Option<f64>) -> Option<usize> {
    let title = normalize(&query.title);
    found.iter().enumerate().min_by(|(_, a), (_, b)| {
        let score = |c: &Candidate| {
            let length = match (c.duration, song_seconds) { (Some(d), Some(s)) => (d - s).abs().min(60.0), _ => 30.0 };
            let named = if !title.is_empty() && normalize(&c.title) == title { 0.0 } else { 20.0 };
            length + named
        };
        score(a).total_cmp(&score(b))
    }).map(|(i, _)| i)
}

/// The published lines, from plain lyrics or (without timestamps) synced ones.
pub fn lines(candidate: &Candidate) -> Vec<String> {
    let text = candidate.plain.clone().filter(|t| !t.trim().is_empty()).or_else(|| candidate.synced.clone()).unwrap_or_default();
    text.lines().map(|l| {
        let l = l.trim();
        // "[01:02.34] words" -> "words"
        if l.starts_with('[') { l.split_once(']').map_or(l, |(_, rest)| rest.trim()) } else { l }
    }).filter(|l| !l.is_empty()).map(str::to_owned).collect()
}

fn normalize(word: &str) -> String {
    word.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// How alike two normalized words are (1 = same).
fn likeness(a: &str, b: &str) -> f64 {
    if a == b { return 1.0; }
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut prev = row[0];
        row[0] = i;
        for j in 1..=b.len() {
            let keep = row[j];
            row[j] = (row[j] + 1).min(row[j - 1] + 1).min(prev + usize::from(a[i - 1] != b[j - 1]));
            prev = keep;
        }
    }
    1.0 - row[b.len()] as f64 / a.len().max(b.len()).max(1) as f64
}

/// Lines the published words up with the transcript and proposes, for each
/// transcript line that differs, the published words it lines up with.
/// The published lyrics may cover more of the song than the transcript.
pub fn check(transcript: &[String], published: &[String]) -> Check {
    let t: Vec<(usize, String)> = transcript.iter().enumerate()
        .flat_map(|(line, text)| text.split_whitespace().map(move |w| (line, w.to_owned())))
        .collect();
    let r: Vec<String> = published.iter().flat_map(|l| l.split_whitespace().map(str::to_owned)).collect();
    let (tn, rn): (Vec<String>, Vec<String>) = (t.iter().map(|w| normalize(&w.1)).collect(), r.iter().map(|w| normalize(w)).collect());
    let (n, m) = (t.len(), r.len());
    if n == 0 || m == 0 { return Check { corrections: Vec::new(), match_ratio: 0.0 }; }
    // Semi-global alignment: skipping published words before and after the
    // transcript is free.
    // Close spellings (lite/light) cost less than unrelated words.
    let sub = |i: usize, j: usize| { let l = likeness(&tn[i], &rn[j]); if l >= 0.999 { 0.0 } else { (1.0 - l).max(0.3) } };
    let mut cost = vec![vec![0.0f64; m + 1]; n + 1];
    for (i, row) in cost.iter_mut().enumerate().skip(1) { row[0] = i as f64; }
    for i in 1..=n {
        for j in 1..=m {
            cost[i][j] = (cost[i - 1][j - 1] + sub(i - 1, j - 1)).min(cost[i - 1][j] + 1.0).min(cost[i][j - 1] + 1.0);
        }
    }
    let mut j = (0..=m).min_by(|&a, &b| cost[n][a].total_cmp(&cost[n][b])).unwrap_or(m);
    let mut i = n;
    // owner[j] = transcript word index each published word lines up with
    let mut owner: Vec<Option<usize>> = vec![None; m];
    let mut matched = 0usize;
    let mut inserted: Vec<usize> = Vec::new();
    while i > 0 && j > 0 {
        if (cost[i][j] - (cost[i - 1][j - 1] + sub(i - 1, j - 1))).abs() < 1e-9 {
            owner[j - 1] = Some(i - 1);
            if sub(i - 1, j - 1) <= 0.6 { matched += 1; }
            i -= 1; j -= 1;
        } else if (cost[i][j] - (cost[i - 1][j] + 1.0)).abs() < 1e-9 {
            i -= 1;
        } else {
            inserted.push(j - 1);
            j -= 1;
        }
    }
    // A published word the transcript missed joins the line of the word
    // before it (or after it, at a line's start).
    for &k in &inserted {
        let before = (0..k).rev().find_map(|x| owner[x]);
        let after = (k + 1..m).find_map(|x| owner[x]);
        owner[k] = match (before, after) {
            (Some(b), Some(a)) if t[b].0 == t[a].0 => Some(b),
            (Some(b), _) => Some(b),
            (None, Some(a)) => Some(a),
            _ => None,
        };
    }
    let mut texts: Vec<Vec<&str>> = vec![Vec::new(); transcript.len()];
    for (k, o) in owner.iter().enumerate() {
        if let Some(w) = o { texts[t[*w].0].push(&r[k]); }
    }
    let match_ratio = matched as f64 / n as f64;
    let corrections = texts.into_iter().enumerate().filter_map(|(index, words)| {
        let after = words.join(" ");
        let before = transcript[index].clone();
        // Only real word changes: case and punctuation are the user's style.
        let words = |s: &str| s.split_whitespace().map(normalize).filter(|w| !w.is_empty()).collect::<Vec<_>>();
        (!after.is_empty() && words(&after) != words(&before))
            .then_some(Correction { index, before, after })
    }).collect();
    Check { corrections, match_ratio }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guesses_from_tags_or_file_name() {
        let header = "Input #0, mp3, from 'x.mp3':\n  Metadata:\n    title           : Afterglow\n    artist          : Nightfall\n  Duration: 00:03:10.00\n    Stream #0:0: Audio: mp3\n    Metadata:\n      title : cover";
        assert_eq!(parse_tags(header), Query { artist: "Nightfall".into(), title: "Afterglow".into() });
        assert_eq!(from_file_name(Path::new("C:/m/Nightfall - Afterglow (Official Audio).mp3")),
            Query { artist: "Nightfall".into(), title: "Afterglow".into() });
        assert_eq!(from_file_name(Path::new("afterglow_final.wav")).title, "afterglow final");
    }

    #[test]
    fn corrects_words_and_keeps_lines() {
        let transcript = vec!["follow the lite".to_owned(), "in to the after glow".to_owned(), "we were never alone".to_owned()];
        let published = vec!["Intro line nobody sang".to_owned(), "Follow the light".to_owned(), "Into the afterglow".to_owned(), "We were never alone".to_owned(), "Outro".to_owned()];
        let check = check(&transcript, &published);
        assert!(check.match_ratio > 0.5, "{}", check.match_ratio);
        let after: Vec<_> = check.corrections.iter().map(|c| (c.index, c.after.as_str())).collect();
        assert_eq!(after, [(0, "Follow the light"), (1, "Into the afterglow")]);
        // a case-only difference is left alone
        assert!(super::check(&["WE WERE NEVER ALONE".to_owned()], &published).corrections.is_empty());
    }

    #[test]
    fn a_different_song_matches_poorly() {
        let check = check(&["hello darkness my old friend".to_owned()], &["Never gonna give you up".to_owned()]);
        assert!(check.match_ratio < 0.4);
    }

    #[test]
    fn synced_lyrics_lose_their_timestamps() {
        let c = Candidate { id: 1, title: "A".into(), artist: "B".into(), album: None, duration: None, plain: None,
            synced: Some("[00:01.00] Hello there\n[00:03.50] General".into()), instrumental: false };
        assert_eq!(lines(&c), ["Hello there", "General"]);
    }
}
