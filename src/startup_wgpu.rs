use eframe::{egui, egui_wgpu, wgpu};
use std::sync::Arc;

pub struct Bands {
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

impl Bands {
    pub fn new(render: &egui_wgpu::RenderState) -> Arc<Self> {
        let device = &render.device;
        let shader = device.create_shader_module(wgpu::include_wgsl!("../assets/startup.wgsl"));
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Sl-Envy startup bands"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vertex"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fragment"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: render.target_format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Sl-Envy startup uniforms"),
            size: 32,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Sl-Envy startup bind group"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        Arc::new(Self { pipeline, uniform, bind_group })
    }

    pub fn paint(self: &Arc<Self>, painter: &egui::Painter, rect: egui::Rect,
        time: f32, morph: f32, opacity: f32,
    ) {
        painter.add(egui_wgpu::Callback::new_paint_callback(rect, Frame {
            bands: self.clone(), time, morph, opacity,
        }));
    }
}

struct Frame {
    bands: Arc<Bands>,
    time: f32,
    morph: f32,
    opacity: f32,
}

impl egui_wgpu::CallbackTrait for Frame {
    fn prepare(
        &self,
        _device: &wgpu::Device,
        queue: &wgpu::Queue,
        screen: &egui_wgpu::ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        _resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let [width, height] = screen.size_in_pixels;
        let mut bytes = [0; 32];
        for (dest, value) in bytes.chunks_exact_mut(4).zip([
            width as f32, height as f32, self.time, self.morph, self.opacity,
        ]) {
            dest.copy_from_slice(&value.to_le_bytes());
        }
        queue.write_buffer(&self.bands.uniform, 0, &bytes);
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        render: &mut wgpu::RenderPass<'static>,
        _resources: &egui_wgpu::CallbackResources,
    ) {
        render.set_pipeline(&self.bands.pipeline);
        render.set_bind_group(0, &self.bands.bind_group, &[]);
        render.draw(0..3, 0..1);
    }
}

