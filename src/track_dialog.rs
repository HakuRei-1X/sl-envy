//! Pass track settings to the Windows Forms dialog and read them back on Apply.
use crate::{media, model::Project};
use serde::{Deserialize, Serialize};
use std::{io, process::{Child, Stdio}};

#[derive(Serialize, Deserialize, PartialEq)]
pub struct Settings {
    show_video: bool, show_audio: bool, show_lyrics: bool, lock_lyrics: bool,
    show_images: bool, show_adjustments: bool, mute_video: bool, mute_audio: bool,
    lane_height: u16,
}

impl Settings {
    pub fn current(p: &Project, height: f32) -> Self {
        Self {
            show_video: p.show_video, show_audio: p.show_audio, show_lyrics: p.show_lyrics, lock_lyrics: p.lock_lyrics,
            show_images: p.show_images, show_adjustments: p.show_adjustments,
            mute_video: p.mute_video, mute_audio: p.mute_audio, lane_height: height.round() as u16,
        }
    }
    pub fn apply(&self, p: &mut Project, height: &mut f32) -> bool {
        *height = self.lane_height.clamp(112,280) as f32;
        let changed = *self != Self::current(p,*height);
        p.show_video = self.show_video;
        p.show_audio = self.show_audio;
        p.show_lyrics = self.show_lyrics;
        p.lock_lyrics = self.lock_lyrics;
        p.show_images = self.show_images;
        p.show_adjustments = self.show_adjustments;
        p.mute_video = self.mute_video;
        p.mute_audio = self.mute_audio;
        changed
    }
}

#[link(name="user32")]
extern "system" { fn GetActiveWindow() -> isize; }

#[derive(Default)]
pub struct Dialog {
    child: Option<Child>,
    pub generation: u64,
    pub original: Option<Settings>,
}

impl Dialog {
    pub fn open(&mut self, state: Settings, generation: u64) -> io::Result<()> {
        if self.child.is_some() { return Ok(()); }
        let path = std::env::current_exe()?.with_file_name("Sl-Envy.Tracks.exe");
        let owner = unsafe { GetActiveWindow() };
        self.child = Some(media::background_command(path)
            .arg(owner.to_string()).arg(serde_json::to_string(&state)?)
            .stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?);
        self.generation = generation;
        self.original = Some(state);
        Ok(())
    }
    pub fn poll(&mut self) -> io::Result<Option<Settings>> {
        let Some(child) = self.child.as_mut() else { return Ok(None) };
        if child.try_wait()?.is_none() { return Ok(None); }
        let output = self.child.take().unwrap().wait_with_output()?;
        if !output.status.success() {
            return Err(io::Error::other(format!("Tracks window exited with {}",output.status)));
        }
        if output.stdout.is_empty() { return Ok(None); }
        Ok(Some(serde_json::from_slice(&output.stdout)?))
    }
}

impl Drop for Dialog {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
