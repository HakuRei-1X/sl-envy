//! Céline in Studio: one chat turn through the engine's AI core (with its
//! safety gate), drafts held here until the user previews, keeps or drops them.
use serde::Serialize;
use sl_envy_engine::{assistant, model::Project, swarm};
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter};

#[derive(Default)]
pub struct Drafts {
    /// The project the drafts were made from, and the drafts themselves.
    pub held: Mutex<Option<(Vec<u8>, Vec<Project>)>>,
}

#[derive(Serialize)]
pub struct DraftView { pub title: String, pub lines: Vec<String> }

#[derive(Serialize)]
pub struct Answer {
    pub reply: String,
    pub drafts: Vec<DraftView>,
    /// Something the page does itself: "undo" or "redo".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
}

/// What Studio knows about Céline's AI: the saved settings and the bundled
/// runtime it found, if any.
#[derive(Serialize)]
pub struct AiStatus { pub prefs: assistant::AiPrefs, pub found: Option<String> }

pub fn status() -> AiStatus {
    let prefs = assistant::ai_prefs();
    let found = assistant::find_runtime(&prefs.ai_assistant_dir).map(|d| d.display().to_string());
    AiStatus { prefs, found }
}

/// Marks an error the UI answers with a "Set up Céline" button.
pub const SETUP: &str = "[setup] ";

pub fn step(app: &AppHandle, text: &str) {
    let _ = app.emit("celine-step", text);
}

/// Said in the chat right away, before the work starts.
pub fn say(app: &AppHandle, text: &str) {
    let _ = app.emit("celine-say", text);
}

/// The workers' hands: Whisper and beat detection on this PC.
struct Hands<'a> { app: &'a AppHandle, job: &'a crate::speech::Job }

impl swarm::Tools for Hands<'_> {
    fn dialogue(&mut self, project: &Project) -> Result<Vec<sl_envy_engine::model::Lyric>, String> {
        crate::speech::transcribe(sl_envy_engine::transcribe::AudioSource::Timeline(project.clone()), self.job, false)
    }
    fn music(&mut self, project: &Project) -> Result<Vec<sl_envy_engine::model::Lyric>, String> { crate::speech::music_lyrics(project, self.job) }
    fn beats(&mut self, project: &Project) -> Result<Vec<f64>, String> {
        let path = sl_envy_engine::beats::Source::active(project, None).map(|s| s.path.to_path_buf()).ok_or("There's no music to find beats in.")?;
        sl_envy_engine::beats::detect(&path)
    }
    fn working(&mut self, what: &str) { step(self.app, what); }
}

/// The outcome of one chat turn.
pub struct Turn { pub reply: String, pub drafts: Vec<assistant::Drafted>, pub action: Option<String> }

fn plain(reply: impl Into<String>) -> Turn { Turn { reply: reply.into(), drafts: Vec::new(), action: None } }

/// One chat turn. Requests the workers understand (transcribe the music,
/// caption the video, cut to the beat, change the look…) run for real; the
/// rest goes to the language model.
pub fn ask(app: &AppHandle, job: &crate::speech::Job, request: &str, history: &[String], project: &Project, playhead: f64) -> Result<Turn, String> {
    if let Some((action, reply)) = ui_command(&request.to_lowercase()) {
        return Ok(Turn { reply: reply.into(), drafts: Vec::new(), action: Some(action.into()) });
    }
    if let Some(reply) = abilities(&request.to_lowercase()) { return Ok(plain(reply)); }
    match swarm::understand(request, project, playhead) {
        swarm::Intent::Greeting => return Ok(plain("Hi, I'm Céline. Tell me an edit, like “write the lyrics from my music”, “add captions”, “cut on the beat” or “make it black and white”. I'll show a draft first, and nothing changes until you keep it.")),
        swarm::Intent::Undo(redo) => return Ok(Turn { reply: if redo { "Redone." } else { "Undone." }.into(), drafts: Vec::new(), action: Some(if redo { "redo" } else { "undo" }.into()) }),
        swarm::Intent::Project(q) => return Ok(plain(swarm::answer_project(&q, project, playhead, None))),
        swarm::Intent::OffTopic => return Ok(plain(swarm::OFF_TOPIC)),
        swarm::Intent::Refused(concern) => return Ok(plain(concern.message())),
        swarm::Intent::Plan(steps, seconds, summary) => return work(app, job, steps, seconds, &summary, project, playhead),
        swarm::Intent::Llm => {}
    }
    let (reply, drafts) = ask_model(app, request, history, project, playhead)?;
    Ok(Turn { reply, drafts, action: None })
}

/// Things Céline does by pressing the app's own buttons: (the action's name in
/// the action search, what she says).
fn ui_command(t: &str) -> Option<(&'static str, &'static str)> {
    let any = |keys: &[&str]| keys.iter().any(|k| t.contains(k));
    let table: [(&[&str], &str, &str); 14] = [
        (&["fullscreen", "full screen", "full-screen"], "Fullscreen", "Toggling fullscreen."),
        (&["focus viewer", "focus mode", "focus the viewer", "distraction free"], "Focus viewer", "Focusing the viewer."),
        (&["open preferences", "open the preferences", "app settings", "open settings", "open the settings", "preferences window"], "Preferences", "Opening Preferences."),
        (&["import media", "import a video", "import video", "add a video", "add footage", "add media", "import footage"], "Import media", "Opening the import dialog."),
        (&["save as"], "Save as", "Saving a copy."),
        (&["save the project", "save my project", "save project", "save it now"], "Save project", "Saving your project."),
        (&["open a project", "open project", "open my project", "load a project"], "Open project", "Choosing a project to open."),
        (&["new project", "start a new project", "start over"], "New project", "Starting a new project."),
        (&["detect beats", "find the beats", "detect the beats", "find beats"], "Detect beats", "Finding the beats in your music."),
        (&["cinematic bars", "letterbox", "add bars", "black bars"], "Cinematic bars", "Adding cinematic bars at the playhead."),
        (&["join the clips", "join clips", "join these clips", "merge the clips"], "Join clips", "Joining the clip at the playhead with the next one."),
        (&["go to the start", "go to start", "jump to the start", "back to the start"], "Go to start", "Back to the start."),
        (&["go to the end", "go to end", "jump to the end"], "Go to end", "Jumping to the end."),
        (&["open the inspector", "show the inspector"], "Inspector", "Showing the inspector."),
    ];
    // Keep it to short commands so "save the lyrics as…" or a long edit request isn't hijacked.
    if t.split_whitespace().count() > 9 { return None; }
    table.iter().find(|(keys, _, _)| any(keys)).map(|(_, name, reply)| (*name, *reply))
}

/// What Céline can do, in answer to "what can you do?".
fn abilities(t: &str) -> Option<&'static str> {
    let asks = ["what can you do", "what do you do", "what are you able", "what are your tools", "list your tools", "what tools"].iter().any(|k| t.contains(k));
    asks.then_some("I do the editing for you and show a draft first, so nothing changes until you keep it. I can:\n• write the lyrics from your music with Whisper, or caption the dialogue in your video\n• cut on the beat, snap cuts to beats, add impacts and velocity ramps\n• cut, split, trim, speed up, mute, fade or delete clips, and close gaps\n• make 30-second promos from the best quotes, remove filler words, search what's said\n• change the look: black and white, teal and orange, neon edges, colour pop, contrast and saturation\n• restyle the captions (size, bold, colour, text effects) and write original lyrics\n• set music volume and lower it under dialogue\n• press the app's buttons: import, save, fullscreen, preferences, detect beats, cinematic bars and more")
}

/// Tells the user what is about to happen, then does it step by step.
fn work(app: &AppHandle, job: &crate::speech::Job, steps: Vec<swarm::Step>, seconds: f64, summary: &str, project: &Project, playhead: f64) -> Result<Turn, String> {
    say(app, &format!("On it: {summary}. I'll show you a draft to preview before anything changes."));
    let mut run = swarm::Run::new(project, seconds);
    let mut hands = Hands { app, job };
    let mut lines = Vec::new();
    let mut failure: Option<String> = None;
    for step in &steps {
        match swarm::execute(step, &mut run, playhead, &mut hands) {
            Ok(line) => { step_done(app, &line); lines.push(line); }
            Err(why) => { failure = Some(why); break; }
        }
    }
    let changed = serde_json::to_vec(&run.draft).ok() != serde_json::to_vec(project).ok();
    let reply = match (&failure, changed) {
        (None, true) => format!("Done. Here's a draft with {} change{}. Preview it, then Keep or ignore it.", lines.len(), if lines.len() == 1 { "" } else { "s" }),
        (None, false) => format!("I checked, and nothing needed changing: {}.", lines.last().cloned().unwrap_or_else(|| summary.into())),
        (Some(why), true) => format!("I got part of the way, then stopped: {why}. Here's what I did manage."),
        (Some(why), false) => format!("I couldn't do that: {why}."),
    };
    let drafts = if changed { vec![assistant::Drafted { title: capitalise(summary), lines, project: run.draft }] } else { Vec::new() };
    Ok(Turn { reply, drafts, action: None })
}

fn capitalise(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
}

fn step_done(app: &AppHandle, text: &str) { step(app, &format!("Done: {text}")); }

fn ask_model(app: &AppHandle, request: &str, history: &[String], project: &Project, playhead: f64)
    -> Result<(String, Vec<assistant::Drafted>), String> {
    let prefs = assistant::ai_prefs();
    let backend = prefs.backend();
    let dir = assistant::find_runtime(&prefs.ai_assistant_dir);
    if backend.kind != 2 && dir.is_none() {
        return Err(format!("{SETUP}I couldn't find my local model yet. Open my settings and pick the folder that holds llama-completion.exe and model.gguf, or point me at an AI server."));
    }
    assistant::set_backend(backend.clone());
    step(app, &match backend.kind { 2 => "Asking your AI server", 1 => "Asking your model", _ => "Asking my local model" }.to_string());
    let dir = dir.unwrap_or_else(|| PathBuf::from("assistant"));
    let answer = assistant::chat(request, history, project, playhead, Some(&dir))?;
    step(app, "Checking the drafts against your project");
    Ok(answer)
}
