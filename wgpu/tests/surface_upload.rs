//! Reconfigure a real Metal surface while iced uploads synthetic images on
//! its worker thread. Run on macOS with:
//! `cargo test -p iced_wgpu --features image --test surface_upload -- --ignored`
#![cfg(all(target_os = "macos", feature = "default", feature = "image"))]

use futures::executor::block_on;
use iced_wgpu::core::{Renderer as _, image, renderer};
use iced_wgpu::graphics::Shell;
use iced_wgpu::{Engine, Renderer, wgpu};
use objc2_quartz_core::CAMetalLayer;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

#[test]
#[ignore = "stress test requiring a Metal device"]
fn resize_during_image_uploads() {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::METAL,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let layer = CAMetalLayer::new();
    // SAFETY: This is a live CAMetalLayer retained until after the surface drops.
    #[allow(unsafe_code)]
    let surface = unsafe {
        instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(
            std::ptr::from_ref(&*layer).cast_mut().cast(),
        ))
    }
    .expect("create Metal surface");
    let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        compatible_surface: Some(&surface),
        ..wgpu::RequestAdapterOptions::default()
    }))
    .expect("request Metal adapter");
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
        .expect("request Metal device");
    let mut config = surface
        .get_default_config(&adapter, 320, 240)
        .expect("surface format");
    surface.configure(&device, &config);
    let engine = Engine::new(
        &adapter,
        device.clone(),
        queue.clone(),
        config.format,
        None,
        Shell::headless(),
    );
    let mut renderer = Renderer::new(engine, renderer::Settings::default());

    const IMAGES: usize = 256;
    let completed = Arc::new(AtomicUsize::new(0));
    let start = Instant::now();
    let mut resizes = 0;
    for n in 0..IMAGES {
        let handle = image::Handle::from_rgba(128, 128, vec![n as u8; 128 * 128 * 4]);
        let counter = Arc::clone(&completed);
        renderer.allocate_image(&handle, move |result| {
            let _ = result.expect("image upload");
            let _ = counter.fetch_add(1, Ordering::Relaxed);
        });
    }
    while completed.load(Ordering::Relaxed) < IMAGES {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "image uploads stalled"
        );
        // Work from the previous frame is still in flight when the window resizes.
        let _ = queue.submit([]);
        config.width ^= 1; // Alternate between 320 and 321 pixels.
        surface.configure(&device, &config);
        renderer.tick();
        resizes += 1;
    }
    eprintln!("{IMAGES} uploads completed across {resizes} surface reconfigurations");
}
