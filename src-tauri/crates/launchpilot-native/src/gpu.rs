//! What the window is drawn with: Direct3D 12 on the graphics card, else on
//! Windows' own software renderer (WARP): where no card is listed, and once more
//! where the window could not be opened with the card (`start`). UNVERIFIED: a
//! window on WARP was never opened, only pictures were drawn with it without one;
//! part of docs/native-vm-test.md.
//!
//! shortcut: a driver that crashes or loses the device later still ends the app;
//! remember it in the settings and begin with WARP if that happens.

use eframe::egui_wgpu::{WgpuConfiguration, WgpuSetup, WgpuSetupCreateNew};
use std::sync::Arc;
use wgpu::DeviceType;

/// The lowest is taken. A game list needs no fast card: on a laptop with two, the
/// saving one. WARP is a `Cpu`.
fn rank(kind: DeviceType) -> u8 {
    match kind {
        DeviceType::IntegratedGpu => 0,
        DeviceType::DiscreteGpu => 1,
        DeviceType::VirtualGpu => 2,
        DeviceType::Other => 3,
        DeviceType::Cpu => 4,
    }
}

/// Runs `open` with the preferred device and, if no window came of it, once with
/// the software renderer only. `opened`: the app was already handed to a window.
pub fn start<E>(open: impl Fn(bool) -> Result<(), E>, opened: impl Fn() -> bool) -> Result<(), E> {
    match open(false) {
        Err(_) if !opened() => open(true),
        done => done,
    }
}

/// `software`: WARP and nothing else.
pub fn options(software: bool) -> WgpuConfiguration {
    let mut setup = WgpuSetupCreateNew::without_display_handle();
    setup.instance_descriptor.backends = wgpu::Backends::DX12;
    setup.native_adapter_selector = Some(Arc::new(move |all, surface| {
        all.iter()
            .filter(|a| !software || a.get_info().device_type == DeviceType::Cpu)
            .filter(|a| surface.is_none_or(|s| a.is_surface_supported(s)))
            .min_by_key(|a| rank(a.get_info().device_type))
            .cloned()
            .ok_or_else(|| "Windows offers no Direct3D 12 device, not even its software one".into())
    }));
    let descriptor = setup.device_descriptor;
    setup.device_descriptor = Arc::new(move |adapter| wgpu::DeviceDescriptor {
        // The default reserves about 150 MB more, for games.
        memory_hints: wgpu::MemoryHints::MemoryUsage,
        ..descriptor(adapter)
    });
    WgpuConfiguration {
        wgpu_setup: WgpuSetup::CreateNew(setup),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_software_renderer_is_the_last_choice() {
        use DeviceType::*;
        let mut all = [Cpu, Other, DiscreteGpu, VirtualGpu, IntegratedGpu];
        all.sort_by_key(|k| rank(*k));
        assert_eq!((all[0], all[4]), (IntegratedGpu, Cpu));
    }

    #[test]
    fn the_software_renderer_is_tried_once_and_only_without_a_window() {
        for (fails, opened, tried) in [
            (vec![], true, vec![false]),
            (vec![false], false, vec![false, true]),
            (vec![false, true], false, vec![false, true]),
            // The app ran and ended with an error: do not open it again.
            (vec![false], true, vec![false]),
        ] {
            let calls = std::cell::RefCell::new(Vec::new());
            let open = |software| {
                calls.borrow_mut().push(software);
                if fails.contains(&software) {
                    Err(software)
                } else {
                    Ok(())
                }
            };
            let ended = start(open, || opened);
            assert_eq!(*calls.borrow(), tried);
            assert_eq!(ended.is_err(), fails.contains(tried.last().unwrap()));
        }
    }

    /// Real devices, no window: the first one refuses, as with a broken driver.
    #[test]
    fn a_device_that_fails_leads_to_the_software_renderer() {
        use eframe::egui_wgpu::{RenderState, RendererOptions};
        let device = std::cell::RefCell::new(None);
        let open = |software| {
            let mut config = options(software);
            let WgpuSetup::CreateNew(setup) = &mut config.wgpu_setup else {
                unreachable!()
            };
            if !software {
                let good = setup.device_descriptor.clone();
                setup.device_descriptor = Arc::new(move |adapter| {
                    let mut d = good(adapter);
                    d.required_limits.max_texture_dimension_2d = u32::MAX;
                    d
                });
            }
            pollster::block_on(async {
                let instance = config.wgpu_setup.new_instance().await;
                let state = RenderState::create(&config, &instance, None, RendererOptions::default()).await?;
                *device.borrow_mut() = Some(state.adapter.get_info().device_type);
                Ok::<_, eframe::egui_wgpu::WgpuError>(())
            })
        };
        assert!(open(false).is_err());
        start(open, || false).unwrap();
        assert_eq!(*device.borrow(), Some(DeviceType::Cpu));
    }
}
