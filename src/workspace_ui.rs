use super::{GRAY, PURPLE};
use eframe::egui::{self, Color32, RichText};

mod presets;
pub use presets::style_presets;

pub fn eyebrow(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(10.0).strong().color(PURPLE));
}

pub fn primary(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).strong().color(Color32::WHITE))
        .fill(Color32::from_rgb(110,79,196))
        .stroke((1.0,Color32::from_rgb(152,121,236)))
}

pub fn nav(ui: &mut egui::Ui, atlas: egui::TextureId, index: usize, title: &str,
    subtitle: &str, selected: bool, height: f32) -> egui::Response {
    let (rect, response)=ui.allocate_exact_size(egui::vec2(ui.available_width(),height),egui::Sense::click());
    response.widget_info(||egui::WidgetInfo::selected(egui::WidgetType::Button,true,selected,title));
    let p=ui.painter_at(rect);
    let color=if selected {Color32::from_rgb(31,28,39)} else if response.hovered() {Color32::from_rgb(34,32,40)} else {Color32::from_rgb(19,18,23)};
    p.rect_filled(rect,9,color);
    if selected || response.has_focus() {
        p.rect_stroke(rect,9,(1.0,PURPLE),egui::StrokeKind::Inside);
        p.rect_filled(egui::Rect::from_min_size(rect.left_top()+egui::vec2(0.0,8.0),egui::vec2(3.0,height-16.0)),2,PURPLE);
    }
    let center=egui::pos2(rect.left()+23.0,rect.center().y);
    p.rect_filled(egui::Rect::from_center_size(center,egui::vec2(29.0,29.0)),7,if selected{Color32::from_rgb(61,49,78)}else{Color32::from_gray(34)});
    let uv=egui::Rect::from_min_max(egui::pos2(index as f32/7.0,0.0),egui::pos2((index+1) as f32/7.0,1.0));
    p.image(atlas,egui::Rect::from_center_size(center,egui::vec2(17.0,17.0)),uv,Color32::from_gray(218));
    let x=rect.left()+46.0;
    p.text(egui::pos2(x,center.y-7.0),egui::Align2::LEFT_CENTER,title,egui::FontId::proportional(13.0),Color32::WHITE);
    p.text(egui::pos2(x,center.y+8.0),egui::Align2::LEFT_CENTER,subtitle,egui::FontId::proportional(10.0),GRAY);
    // The original numbers the three workflow steps: Media 1, Lyrics 2, Export 3.
    let step=match index {0=>Some("1"),1=>Some("2"),6=>Some("3"),_=>None};
    if let Some(step)=step {
        let dot=egui::pos2(rect.right()-17.0,center.y);
        p.circle_filled(dot,8.0,if selected{Color32::from_rgb(91,72,190)}else{Color32::from_gray(36)});
        p.text(dot,egui::Align2::CENTER_CENTER,step,egui::FontId::proportional(10.0),if selected{Color32::WHITE}else{GRAY});
    }
    response
}

pub fn lyric_row_layout(ui: &mut egui::Ui, style: &mut crate::model::Style) -> bool {
    let mut changed = false;
    ui.separator();
    ui.label(RichText::new("Lyric row layout").strong());
    let width = ((ui.available_width() - ui.spacing().item_spacing.x) / 2.0).max(92.0);
    egui::Grid::new("lyric_row_layout").num_columns(2).show(ui, |ui| {
        for (index, (value, label)) in [
            ("normal", "Original"), ("stack3", "3 equal rows"),
            ("stack2", "2 equal rows"), ("single", "1 row"),
        ].into_iter().enumerate() {
            if ui.add_sized([width, 34.0], egui::Button::selectable(style.layout == value, label)).clicked()
                && style.layout != value
            {
                style.layout = value.into();
                changed = true;
            }
            if index % 2 == 1 { ui.end_row(); }
        }
    });
    changed
}

pub fn caption_position(ui: &mut egui::Ui, style: &mut crate::model::Style) -> bool {
    use crate::model::{HorizontalPosition::{Left, Center, Right}, VerticalPosition::{Top, Middle, Bottom}};

    let mut changed = false;
    egui::ComboBox::from_label("Horizontal").selected_text(match style.horizontal {
        Left => "Left", Center => "Center", Right => "Right",
    }).show_ui(ui, |ui| {
        for (value, label) in [(Left, "Left"), (Center, "Center"), (Right, "Right")] {
            changed |= ui.selectable_value(&mut style.horizontal, value, label).changed();
        }
    });

    let mut vertical = style.vertical_position();
    egui::ComboBox::from_label("Vertical").selected_text(match vertical {
        Top => "Top", Middle => "Middle", Bottom => "Bottom",
    }).show_ui(ui, |ui| {
        for (value, label) in [(Top, "Top"), (Middle, "Middle"), (Bottom, "Bottom")] {
            changed |= ui.selectable_value(&mut vertical, value, label).changed();
        }
    });
    changed |= ui.add(egui::Slider::new(&mut style.margin, 0.0..=30.0).text("Margin %")).changed();

    if changed {
        style.vertical = Some(vertical);
        style.center = vertical == Middle;
        style.text_position_pct = None;
    }

    let mut custom = style.text_position_pct.is_some();
    if ui.checkbox(&mut custom, "Custom position").changed() {
        style.text_position_pct = custom.then(|| style.anchor_pct());
        changed = true;
    }
    if let Some([x, y]) = &mut style.text_position_pct {
        changed |= ui.add(egui::Slider::new(x, 0.0..=100.0).text("X %")).changed();
        changed |= ui.add(egui::Slider::new(y, 0.0..=100.0).text("Y %")).changed();
    }
    changed
}
