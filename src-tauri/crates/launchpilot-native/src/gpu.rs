//! What the window is drawn with: Direct3D 12 on the graphics card, else on
//! Windows' own software renderer (WARP). That is meant for a PC without a working
//! graphics driver. UNVERIFIED: a window on WARP was never opened, only pictures
//! were drawn with it without one; part of docs/native-vm-test.md.
//!
//! shortcut: a device that is listed but cannot be created is an error, WARP is not
//! tried after it; eframe cannot start twice, so try the devices here if that happens.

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

pub fn options() -> WgpuConfiguration {
    let mut setup = WgpuSetupCreateNew::without_display_handle();
    setup.instance_descriptor.backends = wgpu::Backends::DX12;
    setup.native_adapter_selector = Some(Arc::new(|all, surface| {
        all.iter()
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
}
