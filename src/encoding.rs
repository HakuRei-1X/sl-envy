use crate::model::Project;
use eframe::egui;
use std::process::Command;

#[derive(Clone,Copy,PartialEq,Default)]
pub enum Platform { #[default] Custom, TikTok, Android, Reel, Story }

#[derive(Clone,Copy,PartialEq,Default)]
enum Quality { Fast, High, #[default] Maximum }

#[derive(Clone,Copy)]
pub struct Settings { platform: Platform, quality: Quality, multiplier: f64 }

impl Default for Settings {
    fn default()->Self { Self { platform:Platform::Custom,quality:Quality::Maximum,multiplier:1.0 } }
}

impl Settings {
    pub fn controls(&mut self, ui:&mut egui::Ui, duration:f64) {
        let platforms=[(Platform::Custom,"Custom"),(Platform::TikTok,"TikTok"),(Platform::Android,"TikTok (Android)"),
            (Platform::Reel,"Instagram Reel"),(Platform::Story,"Instagram Story")];
        let current=platforms.iter().find(|(p,_)| *p==self.platform).unwrap().1;
        egui::ComboBox::from_label("Post to").icon(crate::workspace_ui::chevron).selected_text(current).show_ui(ui,|ui|{
            for (p,name) in platforms {
                if crate::workspace_ui::choice(ui, &mut self.platform,p,name).changed() && p!=Platform::Custom {
                    self.quality=Quality::High; self.multiplier=1.0;
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Quality");
            for (q,name) in [(Quality::Fast,"Fast"),(Quality::High,"High"),(Quality::Maximum,"Maximum")] {
                crate::workspace_ui::choice(ui, &mut self.quality,q,name);
            }
        });
        ui.add_enabled_ui(self.platform==Platform::Custom,|ui| {
            ui.horizontal_wrapped(|ui|{
                ui.label("Bitrate");
                for (m,name) in [(1.0,"Auto"),(1.5,"1.5×"),(2.0,"2×"),(3.0,"3×")] {
                    crate::workspace_ui::choice(ui, &mut self.multiplier,m,name);
                }
            });
        });
        if self.platform==Platform::Story && duration>60.5 {ui.label("This edit exceeds the 60-second Story duration.");}
    }

    // Work on the queued snapshot so choosing a destination preserves the editor canvas.
    pub fn apply_dimensions(self,p:&mut Project) {
        if self.platform==Platform::Custom {return;}
        p.fps=p.fps.min(60.0);
        let short=p.export_width.min(p.export_height);
        if short>1080 {
            let resize=|n| ((n as f64*540.0/short as f64).round_ties_even() as u32)*2;
            p.export_width=resize(p.export_width);
            p.export_height=resize(p.export_height);
        }
    }

    fn rate(self,p:&Project)->f64 {
        if self.platform==Platform::Custom {
            let base=match self.quality { Quality::Fast=>8.0, Quality::High=>18.0,Quality::Maximum=>30.0 };
            let pixels=p.export_height as f64*p.export_width as f64/(1920.0*1080.0);
            return base*self.multiplier*pixels.clamp(0.35,4.0).powf(0.8);
        }
        let (low,high,size):(f64,f64,f64)=match self.platform {
            Platform::TikTok=>(12.0,15.0,287.0),Platform::Android=>(12.0,15.0,72.0),
            Platform::Reel=>(12.0,15.0,1000.0),Platform::Story=>(10.0,12.0,100.0),Platform::Custom=>unreachable!()
        };
        let cap=if p.fps>30.5 {high} else {low};
        cap.min((size*8.0*0.92/p.duration()-0.13).max(1.5))
    }

    pub fn configure(self,cmd:&mut Command,p:&Project,gpu:bool) {
        let platform=self.platform!=Platform::Custom;
        let shift=if platform {2} else {(3.0*self.multiplier.log2()).round_ties_even() as i32};
        let rate=self.rate(p);
        if gpu {
            let (preset,cq,look)=match self.quality {
                Quality::Fast=>("p4",23,"0"),Quality::High=>("p5",19,"20"),Quality::Maximum=>("p7",16,"32")
            };
            cmd.args(["-c:v","h264_nvenc","-preset",preset,"-tune","hq","-rc","vbr","-cq"]).arg((cq-shift).max(10).to_string())
                .args(["-b:v","0","-bf","3"]);
            if self.quality!=Quality::Fast {cmd.args(["-spatial-aq","1","-temporal-aq","1","-rc-lookahead",look]);}
        } else {
            let (preset,crf)=match self.quality {Quality::Fast=>("veryfast",22),Quality::High=>("medium",18),Quality::Maximum=>("slow",15)};
            cmd.args(["-c:v","libx264","-preset",preset,"-crf"]).arg((crf-shift).max(8).to_string()).args(["-aq-mode","3"]);
        }
        cmd.arg("-maxrate").arg(format!("{rate:.1}M")).arg("-bufsize").arg(format!("{:.1}M",rate*2.0))
            .args(["-profile:v","high","-pix_fmt","yuv420p","-c:a","aac","-b:a",if platform {"128k"} else {"256k"}]);
        if platform {
            cmd.args(["-ar","48000","-g"]).arg((p.fps*2.0).round_ties_even().max(1.0).to_string());
            if !gpu {cmd.args(["-flags","+cgop"]);}
        }
        if p.export_height>=720 {cmd.args(["-colorspace","bt709","-color_primaries","bt709","-color_trc","bt709","-color_range","tv"]);}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn android_long_export_matches_reference_budget() {
        let mut p=Project { export_width:2160,export_height:3840,fps:120.0,..Default::default() };
        p.lyrics.push(crate::model::Lyric { start:0.0,end:120.0,text:"end".into(),color:None,confidence:None, reviewed: false,look:None,look_overrides:Default::default(),keyframes:vec![] });
        let s=Settings { platform:Platform::Android,..Default::default() };
        s.apply_dimensions(&mut p);
        assert_eq!((p.export_width,p.export_height,p.fps),(1080,1920,60.0));
        assert!((s.rate(&p)-4.286).abs()<0.0001);
    }
    #[test]
    #[ignore = "requires ffmpeg with libx264/AAC and ffprobe"]
    fn reel_preset_produces_tagged_h264_and_48khz_aac() {
        let dir=tempfile::tempdir().unwrap();
        let path=dir.path().join("reel.mp4");
        let settings=Settings { platform:Platform::Reel,quality:Quality::High,multiplier:1.0 };
        let mut p=Project {export_width:64,export_height:720,fps:120.0,..Default::default()};
        settings.apply_dimensions(&mut p);
        let mut cmd=crate::media::background_ffmpeg();
        cmd.args(["-loglevel","error","-f","lavfi","-i","color=size=64x720:rate=60","-f","lavfi","-i","sine=sample_rate=44100"]);
        settings.configure(&mut cmd,&p,false);
        let result=cmd.args(["-t","0.3"]).arg(&path).output().unwrap();
        assert!(result.status.success(),"{}",String::from_utf8_lossy(&result.stderr));
        let info=Command::new("ffprobe").args(["-v","error","-show_streams","-of","json"]).arg(path).output().unwrap();
        let metadata:serde_json::Value=serde_json::from_slice(&info.stdout).unwrap();
        let video=&metadata["streams"][0]; let audio=&metadata["streams"][1];
        assert_eq!(video["codec_name"],"h264"); assert_eq!(video["color_space"],"bt709");
        assert_eq!(video["r_frame_rate"],"60/1"); assert_eq!(audio["codec_name"],"aac"); assert_eq!(audio["sample_rate"],"48000");
    }

}
