use super::*;

/// Retain the navigation composite independently of whichever image can cover the viewport now.
#[cfg(feature = "editor")]
#[derive(Default)]
pub(crate) struct Navigation {
    previous: Option<Arc<DisplayFrame>>,
}

#[cfg(feature = "editor")]
impl Navigation {
    pub(crate) fn present(
        &mut self,
        device: &wgpu::Device,
        detail: &Arc<DisplayFrame>,
        underlay: Option<&Arc<DisplayFrame>>,
        frame: FrameRaster,
    ) -> Result<Arc<DisplayFrame>, Error> {
        let candidate = match underlay {
            Some(underlay) => DisplayFrame::composite(
                device,
                detail.clone(),
                underlay.clone(),
                frame,
                self.previous.as_ref(),
            )?,
            None => detail.clone(),
        };
        if candidate.composite.is_some() {
            self.previous = Some(candidate.clone());
        } else if !self.previous.as_ref().is_some_and(|old| old.in_flight()) {
            self.previous = None;
        }

        let covers = |view: &DisplayFrame| {
            let raster = view.spec.frame();
            raster.composition == frame.composition
                && (0..2)
                    .all(|i| raster.min.0[i] <= frame.min.0[i] && raster.max.0[i] >= frame.max.0[i])
        };
        // Drawing a held viewport after a pan can expose pixels beyond its texture. Use the
        // coherent whole-image underlay until the latest viewport can have its own composite.
        if !covers(&candidate)
            && let Some(underlay) = underlay.filter(|underlay| covers(underlay))
        {
            return Ok(underlay.clone());
        }
        Ok(candidate)
    }
}

pub(super) struct Composite {
    detail: Arc<DisplayFrame>,
    underlay: Arc<DisplayFrame>,
    group: wgpu::BindGroup,
}

impl DisplayFrame {
    pub fn composite(
        device: &wgpu::Device,
        detail: Arc<Self>,
        underlay: Arc<Self>,
        frame: FrameRaster,
        previous: Option<&Arc<Self>>,
    ) -> Result<Arc<Self>, Error> {
        // Never recursively reconstruct an old composite, mix revisions, or repaint a reference
        // as though it were neutral working support. Only immutable matching colour parents.
        if detail.composite.is_some()
            || underlay.composite.is_some()
            || detail.product.is_none()
            || underlay.product.is_none()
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
                && p.composite.as_ref().is_some_and(|c| {
                    Arc::ptr_eq(&c.detail, &detail) && Arc::ptr_eq(&c.underlay, &underlay)
                })
        }) {
            return Ok(old.clone());
        }
        // Navigation must not accumulate full-display targets behind the GPU. Completion wakes
        // the UI to compose the latest viewport. The held composite still covers only its own raster.
        if let Some(old) = previous.filter(|p| {
            p.composite.is_some()
                && p.in_flight()
                && p.spec.identity == detail.spec.identity
                && p.target == detail.target
        }) {
            return Ok(old.clone());
        }
        let source = detail.product.as_ref().unwrap();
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
            layout: &source.kernels.compose.get_bind_group_layout(0),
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
        Ok(Arc::new(Self {
            image,
            spec,
            capture: detail.capture.clone(),
            target: detail.target,
            product: None,
            recording: None,
            composite: Some(Composite {
                detail,
                underlay,
                group,
            }),
            submitted: Mutex::new(false),
            complete: Arc::new(AtomicBool::new(false)),
        }))
    }
}

impl Composite {
    pub(super) fn ensure_parents(
        &self,
        device: &wgpu::Device,
        queue: &crate::gpu::submission::Queue,
        wake: &(impl Fn() + Clone + Send + 'static),
    ) {
        self.detail.ensure_submitted(device, queue, wake);
        self.underlay.ensure_submitted(device, queue, wake);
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
        pass.set_pipeline(&self.detail.product.as_ref().unwrap().kernels().compose);
        pass.set_bind_group(0, &self.group, &[]);
        pass.draw(0..3, 0..1);
    }
}

pub(super) fn pipeline(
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
