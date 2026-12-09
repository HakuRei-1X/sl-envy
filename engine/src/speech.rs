//! Whisper model names and the transcription options Céline may request.

pub const WHISPER_MODELS: &[(&str, &str)] = &[
    ("Tiny", "tiny"), ("Base", "base"), ("Small", "small"), ("Medium", "medium"),
    ("Large v3 Turbo", "large-v3-turbo"), ("Large v3", "large-v3"),
];

#[derive(Default, Debug, PartialEq, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SpeechOptions {
    pub model: Option<String>,
    pub language: Option<String>,
    pub mode: Option<String>,
    pub lead: Option<f64>,
    pub align: Option<bool>,
}
impl SpeechOptions {
    pub fn validate(&self) -> Result<(), String> {
        if self.model.as_ref().is_some_and(|m| !WHISPER_MODELS.iter().any(|(_,id)|*id==m))
            || self.language.as_ref().is_some_and(|s|s!="auto" && (!(2..=3).contains(&s.len()) || !s.bytes().all(|b| b.is_ascii_lowercase())))
            || self.lead.is_some_and(|n|!(0.0..=0.5).contains(&n))
            || self.mode.as_deref().is_some_and(|s|!matches!(s,"impact"|"word"|"line")) {
            Err("Invalid transcription settings.".into())
        } else { Ok(()) }
    }
    pub fn description(&self)->String {
        let mut parts=vec!["Transcribe timeline audio".to_owned()];
        if let Some(model)=&self.model {parts.push(model.clone());}
        if let Some(lang)=&self.language {parts.push(lang.clone());}
        if let Some(mode)=&self.mode {parts.push(format!("{mode} grouping"));}
        if let Some(lead)=self.lead {parts.push(format!("{lead}s lead-in"));}
        if let Some(align)=self.align {parts.push(format!("word alignment {align}"));}
        parts.join(" · ")
    }
}
