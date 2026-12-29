use super::*;

/// Combines detail with coarse coverage while navigating a working view.
pub struct ViewCompositor {
    device: wgpu::Device,
    pipeline: wgpu::RenderPipeline,
}

pub(super) struct Composite {
    pub(super) submitted: OnceLock<Completion>,
    pipeline: wgpu::RenderPipeline,
    detail: Arc<DisplayFrame>,
    underlay: Arc<DisplayFrame>,
    group: wgpu::BindGroup,
}

impl DisplayFrame {
    pub fn is_composite(&self) -> bool {
        matches!(self.origin, Origin::Navigation(_))
    }
}

impl ViewCompositor {
    pub async fn new(device: &wgpu::Device) -> Result<Arc<Self>, Error> {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let pipeline = pipeline(
            device,
            "coherent navigation coverage",
            include_str!("composite.wgsl"),
        );
        if let Some(error) = scope.pop().await {
            return Err(Error::Gpu(error.to_string()));
        }
        Ok(Arc::new(Self {
            device: device.clone(),
            pipeline,
        }))
    }

    pub fn composite(
        &self,
        detail: Arc<DisplayFrame>,
        underlay: Arc<DisplayFrame>,
        frame: FrameRaster,
        previous: Option<&Arc<DisplayFrame>>,
    ) -> Result<Arc<DisplayFrame>, Error> {
        // Never recursively reconstruct an old composite, mix revisions, or repaint a reference
        // as though it were neutral working support. Only immutable matching colour parents.
        if matches!(detail.origin, Origin::Navigation(_) | Origin::Reference)
            || matches!(underlay.origin, Origin::Navigation(_) | Origin::Reference)
            || !detail.spec.same_source(&underlay.spec)
            || frame.composition.area() != detail.spec.area
            || detail.capture != underlay.capture
            || detail.target != underlay.target
        {
            return Err(Error::Gpu(
                "physical-view underlay and detail identities differ".into(),
            ));
        }
        if detail.spec.frame() == frame {
            return Ok(detail);
        }
        if let Some(old) = previous.filter(|p| {
            p.spec.frame() == frame
                && matches!(&p.origin, Origin::Navigation(c)
                    if Arc::ptr_eq(&c.detail, &detail) && Arc::ptr_eq(&c.underlay, &underlay))
        }) {
            return Ok(old.clone());
        }
        // Navigation must not accumulate full-display targets behind the GPU. Completion wakes
        // the UI to compose the latest viewport. The held composite still covers only its own raster.
        if let Some(old) = previous.filter(|p| {
            p.is_composite()
                && p.in_flight()
                && p.spec.identity == detail.spec.identity
                && p.target == detail.target
        }) {
            return Ok(old.clone());
        }
        let device = &self.device;
        let image = Arc::new(pollster::block_on(DisplayTexture::new(
            device,
            frame.output[0],
            frame.output[1],
            detail.target,
        ))?);
        let maps = [
            mapping(detail.spec.frame(), frame),
            mapping(underlay.spec.frame(), frame),
        ];
        let mut bytes = bytemuck::cast_slice(&[frame.output[0], frame.output[1], 0, 0]).to_vec();
        for m in maps {
            bytes.extend_from_slice(bytemuck::cast_slice(&[
                m.origin[0],
                m.origin[1],
                m.x_axis[0],
                m.x_axis[1],
                m.y_axis[0],
                m.y_axis[1],
                0.,
                0.,
            ]));
        }
        let parameters = uniform(device, &bytes)?;
        let textures =
            [&detail, &underlay].map(|p| p.image.linear.create_view(&Default::default()));
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("coherent detail and coarse-coverage composition"),
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&textures[0]),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&textures[1]),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: parameters.as_entire_binding(),
                },
            ],
        });
        let spec = SourceRequest::for_frame(frame)?.with_identity(detail.spec.identity.clone());
        Ok(Arc::new(DisplayFrame {
            image,
            spec,
            capture: detail.capture.clone(),
            target: detail.target,
            origin: Origin::Navigation(Composite {
                submitted: OnceLock::new(),
                pipeline: self.pipeline.clone(),
                detail,
                underlay,
                group,
            }),
            #[cfg(test)]
            product: None,
        }))
    }
}

impl Composite {
    pub(super) fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &crate::gpu::submission::Queue,
        image: &DisplayTexture,
        wake: &(impl Fn() + Clone + Send + 'static),
    ) {
        self.submitted.get_or_init(|| {
            #[cfg(test)]
            {
                self.detail.ensure_submitted(device, queue, wake);
                self.underlay.ensure_submitted(device, queue, wake);
            }
            let mut encoder = device.create_command_encoder(&Default::default());
            self.encode(&mut encoder, image);
            let (completion, finish) = Completion::pending();
            let wake = wake.clone();
            queue.submit_with_completion([encoder.finish()], move || {
                finish();
                wake();
            });
            completion
        });
    }

    pub(super) fn encode(&self, encoder: &mut wgpu::CommandEncoder, image: &DisplayTexture) {
        let view = image.linear.create_view(&Default::default());
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("accepted current-frame detail/underlay composite"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn pipeline(
    device: &wgpu::Device,
    label: &'static str,
    shader: &'static str,
) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(shader.into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vertex"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fragment"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba32Float,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    })
}

pub(super) fn mapping(old: FrameRaster, frame: FrameRaster) -> TextureMapping {
    let origin = old.source_point([0., 0.]).0;
    let right = old.source_point([f64::from(old.output[0]), 0.]).0;
    let bottom = old.source_point([0., f64::from(old.output[1])]).0;
    let dx = [right[0] - origin[0], right[1] - origin[1]];
    let dy = [bottom[0] - origin[0], bottom[1] - origin[1]];
    let det = dx[0] * dy[1] - dx[1] * dy[0];
    let uv = |p: [f64; 2]| {
        let p = frame.source_point(p).0;
        let p = [p[0] - origin[0], p[1] - origin[1]];
        [
            (p[0] * dy[1] - p[1] * dy[0]) / det,
            (dx[0] * p[1] - dx[1] * p[0]) / det,
        ]
    };
    let start = uv([0., 0.]);
    let x = uv([f64::from(frame.output[0]), 0.]);
    let y = uv([0., f64::from(frame.output[1])]);
    TextureMapping {
        origin: start.map(|v| v as f32),
        x_axis: std::array::from_fn(|c| (x[c] - start[c]) as f32),
        y_axis: std::array::from_fn(|c| (y[c] - start[c]) as f32),
    }
}
