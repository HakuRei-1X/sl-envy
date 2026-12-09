use crate::workspace_ui::labeled_slider;
use eframe::egui;
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoEffects {
    #[serde(rename = "vblur")]
    pub blur: f64,
    #[serde(rename = "sat")]
    pub saturation: f64,
    #[serde(rename = "boost")]
    pub vibrance: f64,
    #[serde(rename = "bright")]
    pub brightness: f64,
    #[serde(rename = "contrast")]
    pub contrast: f64,
    #[serde(rename = "cTemp")]
    pub temperature: f64,
    #[serde(rename = "cTint")]
    pub tint: f64,
    #[serde(rename = "cHue")]
    pub hue: f64,
    #[serde(rename = "cGamma")]
    pub gamma: f64,
    #[serde(rename = "cGray")]
    pub grayscale: f64,
    #[serde(rename = "cSepia")]
    pub sepia: f64,
    #[serde(rename = "cInvert")]
    pub invert: f64,
    #[serde(rename = "vig")]
    pub vignette: f64,
    #[serde(rename = "grain")]
    pub grain: f64,
    #[serde(rename = "sharp")]
    pub sharpen: f64,
    #[serde(rename = "rgbs")]
    pub rgb_split: f64,
    #[serde(rename = "tZoom")]
    pub zoom: f64,
    #[serde(rename = "tRot")]
    pub rotation: f64,
    #[serde(rename = "tFill")]
    pub fill_corners: bool,
    #[serde(rename = "tFlipH")]
    pub flip_horizontally: bool,
    #[serde(rename = "tFlipV")]
    pub flip_vertically: bool,
    #[serde(rename = "post")]
    pub posterize: f64,
    #[serde(rename = "duoOn")]
    pub duotone: bool,
    #[serde(rename = "duoDark")]
    pub shadows: String,
    #[serde(rename = "duoLight")]
    pub highlights: String,
    #[serde(rename = "pix")]
    pub pixelate: f64,
    #[serde(rename = "edge")]
    pub edge_outline: bool,
    #[serde(rename = "flick")]
    pub flicker: f64,
    #[serde(rename = "shake")]
    pub shake: f64,
    #[serde(rename = "shakeSpd")]
    pub shake_speed: f64,
}

impl Default for VideoEffects {
    fn default() -> Self {
        Self {
            blur: 0.0,
            saturation: 100.0,
            vibrance: 0.0,
            brightness: 0.0,
            contrast: 100.0,
            temperature: 0.0,
            tint: 0.0,
            hue: 0.0,
            gamma: 100.0,
            grayscale: 0.0,
            sepia: 0.0,
            invert: 0.0,
            vignette: 0.0,
            grain: 0.0,
            sharpen: 0.0,
            rgb_split: 0.0,
            zoom: 100.0,
            rotation: 0.0,
            fill_corners: true,
            flip_horizontally: false,
            flip_vertically: false,
            posterize: 0.0,
            duotone: false,
            shadows: "#1a0b3d".into(),
            highlights: "#f0abfc".into(),
            pixelate: 0.0,
            edge_outline: false,
            flicker: 0.0,
            shake: 0.0,
            shake_speed: 50.0,
        }
    }
}

impl VideoEffects {
    pub fn controls(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        let id = ui.make_persistent_id("effect_category");
        let mut group = ui.data(|d| d.get_temp::<&'static str>(id)).unwrap_or("Grade");
        for (name, labels) in [("Grade", &["Blur","Saturation","Vibrance","Brightness","Contrast","Temperature","Tint","Hue","Gamma","Grayscale","Sepia","Invert"][..]),
            ("Film", &["Vignette","Grain","Sharpen","RGB split"][..]), ("Frame", &["Zoom","Rotation"][..]),
            ("Stylize", &["Posterize","Pixelate","Flicker","Shake","Shake speed"][..])] {
            if labels.iter().any(|label| crate::workspace_ui::spotlit(ui.ctx(), label)) && group != name {
                group = name;
                ui.data_mut(|d| d.insert_temp(id, group));
            }
        }
        let width = (ui.available_width() - ui.spacing().item_spacing.x) * 0.5;
        egui::Grid::new("effect_categories").num_columns(2).show(ui, |ui| {
            for (index, label) in ["Grade", "Film", "Frame", "Stylize"].into_iter().enumerate() {
                if ui.add_sized([width, 36.0], crate::workspace_ui::option_button(group == label, label)).clicked() {
                    group = label;
                    ui.data_mut(|d| d.insert_temp(id, group));
                }
                if index % 2 == 1 { ui.end_row(); }
            }
        });
        ui.separator();
        if group == "Grade" {
            changed |= labeled_slider(ui, "Blur", crate::workspace_ui::compact_slider(&mut self.blur, 0.0..=20.0, |s| s));
            changed |= labeled_slider(ui, "Saturation", crate::workspace_ui::compact_slider(&mut self.saturation, 0.0..=300.0, |s| s));
            changed |= labeled_slider(ui, "Vibrance", crate::workspace_ui::compact_slider(&mut self.vibrance, 0.0..=100.0, |s| s));
            changed |= labeled_slider(ui, "Brightness", crate::workspace_ui::compact_slider(&mut self.brightness, -50.0..=50.0, |s| s));
            changed |= labeled_slider(ui, "Contrast", crate::workspace_ui::compact_slider(&mut self.contrast, 50.0..=200.0, |s| s));
            changed |= labeled_slider(ui, "Temperature", crate::workspace_ui::compact_slider(&mut self.temperature, -100.0..=100.0, |s| s));
            changed |= labeled_slider(ui, "Tint", crate::workspace_ui::compact_slider(&mut self.tint, -100.0..=100.0, |s| s));
            changed |= labeled_slider(ui, "Hue", crate::workspace_ui::compact_slider(&mut self.hue, -180.0..=180.0, |s| s));
            changed |= labeled_slider(ui, "Gamma", crate::workspace_ui::compact_slider(&mut self.gamma, 40.0..=250.0, |s| s));
            changed |= labeled_slider(ui, "Grayscale", crate::workspace_ui::compact_slider(&mut self.grayscale, 0.0..=100.0, |s| s));
            changed |= labeled_slider(ui, "Sepia", crate::workspace_ui::compact_slider(&mut self.sepia, 0.0..=100.0, |s| s));
            changed |= labeled_slider(ui, "Invert", crate::workspace_ui::compact_slider(&mut self.invert, 0.0..=100.0, |s| s));
        } else if group == "Film" {
            changed |= labeled_slider(ui, "Vignette", crate::workspace_ui::compact_slider(&mut self.vignette, 0.0..=100.0, |s| s));
            changed |= labeled_slider(ui, "Grain", crate::workspace_ui::compact_slider(&mut self.grain, 0.0..=100.0, |s| s));
            changed |= labeled_slider(ui, "Sharpen", crate::workspace_ui::compact_slider(&mut self.sharpen, 0.0..=100.0, |s| s));
            changed |= labeled_slider(ui, "RGB split", crate::workspace_ui::compact_slider(&mut self.rgb_split, 0.0..=20.0, |s| s));
        } else if group == "Frame" {
            changed |= labeled_slider(ui, "Zoom", crate::workspace_ui::compact_slider(&mut self.zoom, 100.0..=400.0, |s| s));
            changed |= labeled_slider(ui, "Rotation", crate::workspace_ui::compact_slider(&mut self.rotation, -45.0..=45.0, |s| s));
            changed |= ui.checkbox(&mut self.fill_corners, "Fill corners").changed();
            changed |= ui.checkbox(&mut self.flip_horizontally, "Flip horizontally").changed();
            changed |= ui.checkbox(&mut self.flip_vertically, "Flip vertically").changed();
        } else if group == "Stylize" {
            changed |= labeled_slider(ui, "Posterize", crate::workspace_ui::compact_slider(&mut self.posterize, 0.0..=16.0, |s| s));
            changed |= ui.checkbox(&mut self.duotone, "Duotone").changed();
            changed |= crate::edit_color(ui, "Shadows", &mut self.shadows, [128; 3]);
            changed |= crate::edit_color(ui, "Highlights", &mut self.highlights, [128; 3]);
            changed |= labeled_slider(ui, "Pixelate", crate::workspace_ui::compact_slider(&mut self.pixelate, 0.0..=60.0, |s| s));
            changed |= ui.checkbox(&mut self.edge_outline, "Edge outline").changed();
            changed |= labeled_slider(ui, "Flicker", crate::workspace_ui::compact_slider(&mut self.flicker, 0.0..=100.0, |s| s));
            changed |= labeled_slider(ui, "Shake", crate::workspace_ui::compact_slider(&mut self.shake, 0.0..=10.0, |s| s));
            changed |= labeled_slider(ui, "Shake speed", crate::workspace_ui::compact_slider(&mut self.shake_speed, 10.0..=100.0, |s| s));
        }
        changed
    }
}

impl VideoEffects {
    pub fn filters(&self, width: u32, height: u32) -> Vec<String> {
        let mut filters = Vec::new();
        let scale = height as f64 / 1080.0;
        if self.blur > 0.0 { filters.push(format!("gblur=sigma={:.2}", self.blur * scale)); }
        if self.contrast != 100.0 || self.saturation != 100.0 {
            filters.push(format!("eq=contrast={:.3}:saturation={:.3}", self.contrast / 100.0, self.saturation / 100.0));
        }
        if self.brightness != 0.0 {
            let gain = (1.0 + self.brightness / 100.0).max(0.0);
            filters.push(format!("format=gbrp,colorchannelmixer=rr={gain:.4}:gg={gain:.4}:bb={gain:.4},format=yuv420p"));
        }
        if self.vibrance > 0.0 { filters.push(format!("vibrance=intensity={:.3}", self.vibrance / 50.0)); }
        let mut rgb = Vec::new();
        let t = self.temperature / 100.0;
        let n = self.tint / 100.0;
        if t != 0.0 || n != 0.0 {
            rgb.push(format!("colorchannelmixer=rr={:.4}:gg={:.4}:bb={:.4}", 1.0+0.25*t+0.15*n, 1.0-0.2*n, 1.0-0.25*t+0.15*n));
        }
        let sepia = (self.sepia / 100.0).clamp(0.0, 1.0);
        if sepia > 0.005 {
            let channels = [("rr",0.393),("rg",0.769),("rb",0.189),("gr",0.349),("gg",0.686),
                ("gb",0.168),("br",0.272),("bg",0.534),("bb",0.131)];
            let values: Vec<_> = channels.iter().enumerate().map(|(i, (name, coefficient))| {
                let identity = if i % 4 == 0 { 1.0 - sepia } else { 0.0 };
                format!("{name}={:.4}", identity + sepia * coefficient)
            }).collect();
            rgb.push(format!("colorchannelmixer={}", values.join(":")));
        }
        let invert = (self.invert/100.0).clamp(0.0,1.0);
        if invert > 0.005 {
            let expr = format!("val*{:.4}+{:.3}", 1.0-2.0*invert, 255.0*invert);
            rgb.push(format!("lutrgb=r='{expr}':g='{expr}':b='{expr}'"));
        }
        if !rgb.is_empty() { filters.push(format!("format=gbrp,{},format=yuv420p", rgb.join(","))); }
        if (self.gamma-100.0).abs() > 0.4 { filters.push(format!("eq=gamma={:.3}", (self.gamma/100.0).clamp(0.4,2.5))); }
        if self.hue.abs() > 0.5 { filters.push(format!("hue=h={:.2}", self.hue.clamp(-180.0,180.0))); }
        if self.grayscale > 0.5 { filters.push(format!("hue=s={:.3}", 1.0-(self.grayscale/100.0).clamp(0.0,1.0))); }
        if self.flip_horizontally { filters.push("hflip".into()); }
        if self.flip_vertically { filters.push("vflip".into()); }
        let even = |v: f64| (v / 2.0).round_ties_even() as u32 * 2;
        let (w, h) = (width as f64, height as f64);
        let mut zoom = (self.zoom/100.0).clamp(1.0,4.0);
        if self.rotation.abs() > 0.01 {
            let angle = self.rotation.clamp(-45.0,45.0).to_radians();
            filters.push(format!("rotate=a={angle:.5}:ow=iw:oh=ih:c=black:bilinear=1"));
            if self.fill_corners { zoom *= angle.cos() + angle.abs().sin() * (w/h).max(h/w); }
        }
        if zoom > 1.003 { filters.push(format!("scale={}:{}:flags=bicubic,crop={width}:{height}", even(w*zoom), even(h*zoom))); }
        let levels = self.posterize.clamp(0.0,16.0) as u32;
        if levels >= 2 {
            let lut = format!("floor(val*{levels}/256)*255/{}", levels-1);
            filters.push(format!("format=gbrp,lutrgb=r='{lut}':g='{lut}':b='{lut}',format=yuv420p"));
        }
        if self.duotone {
            let dark = egui::Color32::from_hex(&self.shadows).unwrap_or(egui::Color32::BLACK).to_array();
            let light = egui::Color32::from_hex(&self.highlights).unwrap_or(egui::Color32::WHITE).to_array();
            let curves: Vec<_> = ["r","g","b"].iter().enumerate().map(|(i, ch)|
                format!("{ch}='0/{:.3} 1/{:.3}'", dark[i] as f64/255.0, light[i] as f64/255.0)).collect();
            filters.push(format!("format=gbrp,hue=s=0,format=gbrp,curves={},format=yuv420p", curves.join(":")));
        }
        let px = self.pixelate.clamp(0.0,60.0) as u32;
        if px >= 2 { filters.push(format!("scale=w='max(2,trunc(iw/{px}/2)*2)':h='max(2,trunc(ih/{px}/2)*2)':flags=area,scale={width}:{height}:flags=neighbor")); }
        if self.edge_outline { filters.push("edgedetect=mode=colormix:high=0.25:low=0.08,format=yuv420p".into()); }
        if self.flicker > 0.4 { filters.push(format!("eq=brightness='{:.4}*sin(t*37)*sin(t*91+1.3)':eval=frame", (self.flicker/100.0)*0.45*0.5)); }
        let shake = (self.shake/100.0).clamp(0.0,0.1);
        if shake > 0.0005 {
            let speed = self.shake_speed.clamp(10.0,100.0)/50.0;
            filters.push(format!("scale={}:{}:flags=bicubic", even(w*(1.0+2.0*shake)), even(h*(1.0+2.0*shake))));
            filters.push(format!("crop={width}:{height}:x='(in_w-out_w)/2+{:.2}*sin(t*{:.3})':y='(in_h-out_h)/2+{:.2}*sin(t*{:.3}+2)'", shake*w,47.0*speed,shake*h,61.0*speed));
        }
        let split = self.rgb_split.max(0.0)*scale;
        if split > 0.3 {
            let px = split.round_ties_even() as i32;
            filters.push(format!("format=gbrp,rgbashift=rh=-{px}:bh={px},format=yuv420p"));
        }
        if self.sharpen > 0.5 { filters.push(format!("unsharp=lx=5:ly=5:la={:.3}", self.sharpen/50.0)); }
        if self.grain > 0.5 { filters.push(format!("noise=alls={:.1}:allf=t+u", self.grain*0.6)); }
        if self.vignette > 0.5 { filters.push(format!("vignette=angle={:.4}", std::f64::consts::PI*(0.5-self.vignette*0.00375))); }
        filters
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Adjustment {
    pub start: f64, pub end: f64,
    #[serde(rename = "bri")] pub brightness: f64,
    #[serde(rename = "con")] pub contrast: f64,
    #[serde(rename = "sat")] pub saturation: f64,
    pub hue: f64, pub blur: f64,
}

impl Default for Adjustment {
    fn default() -> Self {
        Self { start: 0.0, end: 5.0, brightness: 0.0, contrast: 100.0, saturation: 100.0, hue: 0.0, blur: 0.0 }
    }
}

impl Adjustment {
    pub(crate) fn filter_range(&self) -> Option<(f64, f64)> {
        let start = self.start.max(0.0);
        if self.end <= start + 0.01 { return None; }
        Some((start, self.end))
    }

    pub fn filters(&self, height: u32) -> Vec<String> {
        let mut filters = Vec::new();
        let Some((start, end)) = self.filter_range() else { return filters; };
        let when = format!("enable='between(t,{start:.3},{end:.3})'");
        if self.brightness != 0.0 || self.contrast != 100.0 || self.saturation != 100.0 {
            filters.push(format!("eq=brightness={:.3}:contrast={:.3}:saturation={:.3}:{when}",
                (self.brightness/100.0).clamp(-1.0,1.0), (self.contrast/100.0).clamp(0.0,2.0), (self.saturation/100.0).clamp(0.0,3.0)));
        }
        if self.hue != 0.0 { filters.push(format!("hue=h={:.2}:{when}", self.hue.clamp(-180.0,180.0))); }
        let blur = self.blur.clamp(0.0,60.0)*height as f64/1080.0;
        if blur > 0.01 { filters.push(format!("gblur=sigma={blur:.2}:{when}")); }
        filters
    }
}

pub fn adjustment_controls(ui: &mut egui::Ui, project: &mut crate::model::Project, playhead: f64) -> bool {
    let mut changed = false;
    crate::workspace_ui::fold(ui, "Adjustment layers", false, |ui| {
        changed |= ui.checkbox(&mut project.show_adjustments, "Show adjustment layers").changed();
        if crate::workspace_ui::button(ui, "Add adjustment at playhead").clicked() {
            let start = playhead.min((project.duration()-0.5).max(0.0));
            project.adjustments.push(Adjustment { start, end: (start+5.0).min(project.duration().max(start+0.5)), ..Default::default() });
            changed = true;
        }
        let mut remove = None;
        for (i, a) in project.adjustments.iter_mut().enumerate() {
            ui.collapsing(format!("Adjustment {}", i+1), |ui| {
                changed |= ui.add(egui::DragValue::new(&mut a.start).range(0.0..=(a.end-0.01).max(0.0)).speed(0.05).prefix("Start ")).changed();
                changed |= ui.add(egui::DragValue::new(&mut a.end).range(a.start+0.01..=36000.0).speed(0.05).prefix("End ")).changed();
                for (label, value, range) in [("Brightness",&mut a.brightness,-100.0..=100.0),("Contrast",&mut a.contrast,0.0..=200.0),
                    ("Saturation",&mut a.saturation,0.0..=300.0),("Hue",&mut a.hue,-180.0..=180.0),("Blur",&mut a.blur,0.0..=60.0)] {
                    changed |= ui.add(crate::workspace_ui::compact_slider(value, range, |s| s.text(label))).changed();
                }
                if crate::workspace_ui::button(ui, "Remove adjustment").clicked() { remove = Some(i); }
            });
        }
        if let Some(i) = remove { project.adjustments.remove(i); changed = true; }
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_effect_categories_preserves_settings_and_shows_their_controls() {
        let ctx = egui::Context::default();
        let mut effects = VideoEffects::default();
        let mut frame = |events| {
            let output = ctx.run(egui::RawInput { events, ..Default::default() }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.set_width(280.0);
                    assert!(!effects.controls(ui));
                });
            });
            output.shapes.into_iter().filter_map(|shape| match shape.shape {
                egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.visual_bounding_rect().center())),
                _ => None,
            }).collect::<std::collections::HashMap<_, _>>()
        };
        frame(vec![]);
        let mut labels = frame(vec![]);
        for (category, field) in [("Film", "Vignette"), ("Frame", "Rotation"), ("Stylize", "Posterize"), ("Grade", "Saturation")] {
            let pos = labels[category];
            for pressed in [true, false] {
                labels = frame(vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
                    pos, pressed, button: egui::PointerButton::Primary, modifiers: Default::default(),
                }]);
            }
            assert!(labels.contains_key(field), "{category} should show {field}");
        }
    }

    #[test]
    fn effect_sliders_use_compact_single_rows() {
        let ctx = egui::Context::default();
        let mut effects = VideoEffects::default();
        let output = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.set_width(280.0);
                effects.controls(ui);
            });
        });
        let labels = output.shapes.into_iter().filter_map(|shape| match shape.shape {
            egui::Shape::Text(text) => Some((text.galley.text().to_owned(), text.visual_bounding_rect().center())),
            _ => None,
        }).collect::<std::collections::HashMap<_, _>>();
        let row_pitch = labels["Saturation"].y - labels["Blur"].y;
        assert!(row_pitch > 0.0 && row_pitch < 30.0, "slider rows should stay compact: {row_pitch}");
        assert!(labels["Vibrance"].y - labels["Saturation"].y < 30.0);
    }

    #[test]
    fn filters_match_python_211_reference() {
        // Generated from Sl-Envy 2.1.1 video_filters and adjust_filters at 640x360.
        let fixture: serde_json::Value = serde_json::from_str(include_str!("../tests/fixtures/video_fx_211.json")).unwrap();
        let style: VideoEffects = serde_json::from_value(fixture["style"].clone()).unwrap();
        let adj: Adjustment = serde_json::from_value(fixture["adjustment"].clone()).unwrap();
        assert_eq!(style.filters(640,360).join(","),fixture["filters"].as_str().unwrap());
        assert_eq!(adj.filters(360).join(","),fixture["adjust_filters"].as_str().unwrap());
    }
}
