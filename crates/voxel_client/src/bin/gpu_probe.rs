fn main() -> Result<(), Box<dyn std::error::Error>> {
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))?;
    println!("{:?}", adapter.get_info());
    let (device, _queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))?;

    let ctx: egui::Context = egui_winit::egui::Context::default();
    let _renderer =
        egui_wgpu::Renderer::new(&device, wgpu::TextureFormat::Bgra8Unorm, Default::default());
    let mut probe = voxel_sim::probe::Probe::new(6)?;
    probe.step(0);
    println!(
        "GPU device ready, egui scale {}, simulation probe {:016x}",
        ctx.pixels_per_point(),
        probe.state()
    );
    Ok(())
}
