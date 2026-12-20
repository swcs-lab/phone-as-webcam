//! wgpu NV12 preview renderer for nsh `gpu_view`.
//!
//! Adapted from the user's nsh NV12 video-preview spike: planar NV12 frames
//! (tightly packed Y plane of `width * height` bytes followed by interleaved
//! UV pairs) are uploaded into `R8Unorm` and `Rg8Unorm` textures with 256-byte
//! row padding and sampled by a BT.601 limited-range shader. The frame is
//! aspect-fitted into the view as a quad strictly inside the displayed image
//! rectangle (no edge smearing into letterbox/pillarbox bars) and only
//! uploaded when the shared preview slot reports a new sequence number.

use std::sync::Arc;

use nsh_gpu::{
    wgpu,
    GpuContext,
    GpuFrame,
    GpuRenderer,
};
use phone_as_webcam_host::PreviewFrame;

use crate::{
    backend::PreviewSlot,
    model::valid_nv12_layout,
};

/// Dark placeholder colour shown when no frame is available. nsh's Windows
/// `gpu_view` target is `Bgra8Unorm` (sRGB-encoded values written verbatim,
/// no linear-to-sRGB conversion), so these are the sRGB components of the
/// container's `rgb(0x0b0c0f)`.
const PLACEHOLDER: wgpu::Color = wgpu::Color {
    r: 11.0 / 255.0,
    g: 12.0 / 255.0,
    b: 15.0 / 255.0,
    a: 1.0,
};

/// GPU resources for the current frame size.
struct Planes {
    width: u32,
    height: u32,
    y_tex: wgpu::Texture,
    uv_tex: wgpu::Texture,
    bind_group: wgpu::BindGroup,
}

/// NV12 GPU preview renderer.
pub struct Nv12Renderer {
    slot: Arc<PreviewSlot>,
    pipeline: Option<(wgpu::TextureFormat, wgpu::RenderPipeline)>,
    layout: Option<wgpu::BindGroupLayout>,
    sampler: Option<wgpu::Sampler>,
    uniforms: Option<wgpu::Buffer>,
    planes: Option<Planes>,
    seen_seq: Option<u64>,
    uploaded_seq: Option<u64>,
    y_pad: Vec<u8>,
    uv_pad: Vec<u8>,
}

impl Nv12Renderer {
    /// Creates a renderer that pulls frames from `slot`.
    pub fn new(slot: Arc<PreviewSlot>) -> Self {
        Self {
            slot,
            pipeline: None,
            layout: None,
            sampler: None,
            uniforms: None,
            planes: None,
            seen_seq: None,
            uploaded_seq: None,
            y_pad: Vec::new(),
            uv_pad: Vec::new(),
        }
    }

    /// Builds the format-independent bind group layout and the render pipeline
    /// for `format`.
    fn ensure_pipeline(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat) {
        if self.pipeline.as_ref().is_some_and(|(f, _)| *f == format) {
            return;
        }
        let layout = self.layout.clone().unwrap_or_else(|| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("nv12 layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                ],
            })
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("nv12 shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("nv12 pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("nv12 pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        self.layout = Some(layout);
        self.pipeline = Some((format, pipeline));
    }

    /// (Re)creates the Y/UV textures and bind group when the frame size changes.
    fn ensure_planes(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        if self
            .planes
            .as_ref()
            .is_some_and(|p| p.width == width && p.height == height)
        {
            return;
        }
        let (Some(layout), Some(sampler), Some(uniforms)) = (
            self.layout.as_ref(),
            self.sampler.as_ref(),
            self.uniforms.as_ref(),
        ) else {
            return;
        };

        let y_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("nv12 y"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let uv_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("nv12 uv"),
            size: wgpu::Extent3d {
                width: width / 2,
                height: height / 2,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rg8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let y_view = y_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let uv_view = uv_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("nv12 bind group"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&y_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&uv_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: uniforms.as_entire_binding(),
                },
            ],
        });
        self.planes = Some(Planes {
            width,
            height,
            y_tex,
            uv_tex,
            bind_group,
        });
        self.uploaded_seq = None;
    }

    /// Uploads tightly packed NV12 planes into the padded row layout wgpu
    /// requires. Returns `false` when the data does not match `width`/`height`.
    fn upload_planes(
        &mut self,
        queue: &wgpu::Queue,
        preview: &PreviewFrame,
        width: u32,
        height: u32,
    ) -> bool {
        let Some(planes) = self.planes.as_ref() else {
            return false;
        };
        if planes.width != width || planes.height != height {
            return false;
        }
        if !valid_nv12_layout(width, height, preview.data.len()) {
            return false;
        }

        let w = width as usize;
        let h = height as usize;
        let (y_src, uv_src) = preview.data.split_at(w * h);

        // Y plane: `height` rows of `width` bytes, padded to 256-byte rows.
        let y_stride = align256(width);
        let y_stride_usize = y_stride as usize;
        self.y_pad.resize(y_stride_usize * h, 0);
        for row in 0..h {
            let src = row * w;
            let dst = row * y_stride_usize;
            self.y_pad[dst..dst + w].copy_from_slice(&y_src[src..src + w]);
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &planes.y_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &self.y_pad,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(y_stride),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );

        // UV plane: interleaved RG8, `width / 2` texels per row = `width` bytes.
        let uv_h = height / 2;
        let uv_h_usize = uv_h as usize;
        let uv_stride = align256(width);
        let uv_stride_usize = uv_stride as usize;
        self.uv_pad.resize(uv_stride_usize * uv_h_usize, 0);
        for row in 0..uv_h_usize {
            let src = row * w;
            let dst = row * uv_stride_usize;
            self.uv_pad[dst..dst + w].copy_from_slice(&uv_src[src..src + w]);
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &planes.uv_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &self.uv_pad,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(uv_stride),
                rows_per_image: Some(uv_h),
            },
            wgpu::Extent3d {
                width: width / 2,
                height: uv_h,
                depth_or_array_layers: 1,
            },
        );
        true
    }
}

impl GpuRenderer for Nv12Renderer {
    fn prepare(&mut self, cx: &GpuContext<'_>) {
        let device = cx.device();
        if self.sampler.is_none() {
            self.sampler = Some(device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("nv12 sampler"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }));
        }
        if self.uniforms.is_none() {
            self.uniforms = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("nv12 uniforms"),
                size: 16,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
    }

    fn animating(&self) -> bool {
        // Demand-driven: the UI bumps the `tick` prop when a new preview frame
        // is published or the preview is cleared.
        false
    }

    fn render(&mut self, frame: &mut GpuFrame<'_>) {
        let device = frame.device();
        let target_format = frame.format();
        let target_width = frame.width();
        let target_height = frame.height();
        if target_width == 0 || target_height == 0 {
            return;
        }

        if self.sampler.is_none() || self.uniforms.is_none() {
            self.prepare(&GpuContext::new(device, frame.queue()));
        }
        self.ensure_pipeline(device, target_format);

        let (seq, preview) = self.slot.latest();
        let new_seq = self.seen_seq != Some(seq);
        if new_seq {
            self.seen_seq = Some(seq);
        }

        let mut ready: Option<(u32, u32)> = None;
        match preview {
            Some(preview)
                if valid_nv12_layout(preview.width, preview.height, preview.data.len()) =>
            {
                let (width, height) = (preview.width, preview.height);
                self.ensure_planes(device, width, height);
                let needs_upload = new_seq || self.uploaded_seq != Some(seq);
                if needs_upload && self.upload_planes(frame.queue(), &preview, width, height) {
                    self.uploaded_seq = Some(seq);
                }
                let planes_match = self
                    .planes
                    .as_ref()
                    .is_some_and(|p| p.width == width && p.height == height);
                if planes_match && self.uploaded_seq == Some(seq) {
                    ready = Some((width, height));
                }
            }
            _ => {
                // Placeholder: release the NV12 textures until a valid frame
                // arrives again.
                self.planes = None;
                self.uploaded_seq = None;
            }
        }

        if let Some((width, height)) = ready {
            if let Some(uniforms) = self.uniforms.as_ref() {
                let values = [
                    width as f32,
                    height as f32,
                    target_width as f32,
                    target_height as f32,
                ];
                let mut bytes = [0u8; 16];
                for (index, value) in values.iter().enumerate() {
                    bytes[index * 4..index * 4 + 4].copy_from_slice(&value.to_ne_bytes());
                }
                frame.queue().write_buffer(uniforms, 0, &bytes);
            } else {
                ready = None;
            }
        }

        let target = frame.target().clone();
        let encoder = frame.encoder();
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("nv12 pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(PLACEHOLDER),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        if ready.is_some() {
            if let (Some((_, pipeline)), Some(planes)) =
                (self.pipeline.as_ref(), self.planes.as_ref())
            {
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &planes.bind_group, &[]);
                // Two triangles (six vertices): the fullscreen-triangle trick
                // used by the spike would extend past the aspect-fit rectangle
                // and smear clamped edge pixels into letterbox/pillarbox bars.
                pass.draw(0..6, 0..1);
            }
        }
    }
}

/// Rounds `value` up to the next multiple of 256 (wgpu row alignment).
pub fn align256(value: u32) -> u32 {
    value.saturating_add(255) & !255
}

/// BT.601 limited-range NV12 -> RGB shader with aspect-fit quad placement.
const SHADER: &str = r"
struct Uniforms {
    frame_size: vec2f,
    target_size: vec2f,
};
@group(0) @binding(0) var y_tex: texture_2d<f32>;
@group(0) @binding(1) var uv_tex: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;
@group(0) @binding(3) var<uniform> u: Uniforms;

struct VsOut {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
};

@vertex
fn vs(@builtin(vertex_index) i: u32) -> VsOut {
    // Unit quad as two triangles: every emitted vertex stays inside the
    // aspect-fit rectangle scaled by `ndc`, so sampling never leaves 0..1.
    var corners = array<vec2f, 6>(
        vec2f(-1.0, -1.0),
        vec2f(1.0, -1.0),
        vec2f(1.0, 1.0),
        vec2f(-1.0, -1.0),
        vec2f(1.0, 1.0),
        vec2f(-1.0, 1.0),
    );
    let q = corners[i];
    let scale = min(u.target_size.x / u.frame_size.x, u.target_size.y / u.frame_size.y);
    let disp = u.frame_size * scale;
    let ndc = disp / u.target_size;
    var out: VsOut;
    out.pos = vec4f(q.x * ndc.x, q.y * ndc.y, 0.0, 1.0);
    out.uv = vec2f(q.x * 0.5 + 0.5, 1.0 - (q.y * 0.5 + 0.5));
    return out;
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4f {
    let y = textureSample(y_tex, samp, in.uv).r;
    let uv = textureSample(uv_tex, samp, in.uv).rg - vec2f(0.5, 0.5);
    let c = (y - 16.0 / 255.0) * (255.0 / 219.0);
    let r = c + 1.596 * uv.y;
    let g = c - 0.391 * uv.x - 0.813 * uv.y;
    let b = c + 2.018 * uv.x;
    return vec4f(clamp(vec3f(r, g, b), vec3f(0.0), vec3f(1.0)), 1.0);
}
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn align256_rounds_up_to_wgpu_row_alignment() {
        assert_eq!(align256(0), 0);
        assert_eq!(align256(1), 256);
        assert_eq!(align256(255), 256);
        assert_eq!(align256(256), 256);
        assert_eq!(align256(257), 512);
        assert_eq!(align256(640), 768);
        assert_eq!(align256(1280), 1280);
        assert_eq!(align256(1920), 2048);
        // Saturating add never wraps to a tiny stride.
        assert!(align256(u32::MAX) >= u32::MAX - 255);
    }

    #[test]
    fn shader_contains_bt601_coefficients_and_aspect_fit() {
        assert!(SHADER.contains("1.596"));
        assert!(SHADER.contains("0.391"));
        assert!(SHADER.contains("0.813"));
        assert!(SHADER.contains("2.018"));
        assert!(SHADER.contains("u.target_size"));
        // Aspect-fit quad (two triangles) rather than an oversized fullscreen
        // triangle that would smear edge pixels into the bars.
        assert!(SHADER.contains("array<vec2f, 6>"));
        assert!(!SHADER.contains("array<vec2f, 3>"));
    }
}
