//! Native GPU instance setup, fallible allocation and shared queue submission.

pub mod allocation;
pub mod submission;

pub fn backends() -> wgpu::Backends {
    if cfg!(target_os = "macos") {
        wgpu::Backends::METAL
    } else {
        wgpu::Backends::VULKAN
    }
}

pub fn instance() -> wgpu::Instance {
    let mut backend_options = wgpu::BackendOptions::default();
    if cfg!(windows) {
        backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::default_dynamic_dxc();
    }
    wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: backends(),
        backend_options,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    })
}
