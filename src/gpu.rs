//! Elección de la GPU y del backend gráfico.
//!
//! Medido en un equipo con una RTX 3060 (espacio de trabajo privado, lo que enseña el
//! Administrador de tareas): **OpenGL ≈ 44 MB** frente a **DirectX 12 ≈ 118 MB**. La diferencia es
//! memoria del driver. Por eso se prefiere OpenGL, y DirectX 12 queda de respaldo: cubre equipos
//! sin OpenGL útil (VMs, Windows recién instalado sin drivers) gracias a WARP, el render por
//! software de Windows. Vulkan no se abre: carga capas de terceros (overlays de juegos) y llena el
//! log de errores. `WGPU_BACKEND` (`gl`, `dx12`…) sigue sirviendo para forzar uno al depurar.

use std::sync::Arc;

use eframe::egui_wgpu::{WgpuConfiguration, WgpuSetup, wgpu};
use wgpu::{Backend, DeviceType};

pub fn wgpu_options() -> WgpuConfiguration {
    let mut options = WgpuConfiguration::default();
    if let WgpuSetup::CreateNew(setup) = &mut options.wgpu_setup {
        setup.instance_descriptor.backends =
            wgpu::Backends::from_env().unwrap_or(wgpu::Backends::GL | wgpu::Backends::DX12);
        setup.power_preference = wgpu::PowerPreference::from_env().unwrap_or(wgpu::PowerPreference::LowPower);
        setup.native_adapter_selector = Some(Arc::new(select_adapter));
    }
    options
}

fn select_adapter(adapters: &[wgpu::Adapter], surface: Option<&wgpu::Surface<'_>>) -> Result<wgpu::Adapter, String> {
    let chosen = adapters
        .iter()
        .filter(|a| surface.is_none_or(|s| a.is_surface_supported(s)))
        .map(|a| (a, a.get_info()))
        .filter_map(|(a, info)| rank(info.backend, info.device_type).map(|r| (r, a, info)))
        .min_by_key(|(r, _, _)| *r);

    match chosen {
        Some((_, adapter, info)) => {
            tracing::info!(name = %info.name, backend = ?info.backend, kind = ?info.device_type, driver = %info.driver_info, "GPU elegida");
            Ok(adapter.clone())
        }
        None => {
            let seen: Vec<String> = adapters
                .iter()
                .map(|a| {
                    let i = a.get_info();
                    format!("{} ({:?}, {:?})", i.name, i.backend, i.device_type)
                })
                .collect();
            Err(format!("ninguna GPU sirve para dibujar la ventana; disponibles: [{}]", seen.join(", ")))
        }
    }
}

/// Menor es mejor. `None` = no usar nunca.
fn rank(backend: Backend, kind: DeviceType) -> Option<u8> {
    let hardware = |k: DeviceType| match k {
        DeviceType::IntegratedGpu => 0, // en portátiles con dos GPU, la de bajo consumo
        DeviceType::DiscreteGpu => 1,
        DeviceType::Other | DeviceType::VirtualGpu => 2,
        DeviceType::Cpu => 3,
    };
    match (backend, kind) {
        // OpenGL por software (p. ej. el GDI de Windows o llvmpipe) va peor que WARP.
        (Backend::Gl, DeviceType::Cpu) => None,
        (Backend::Gl, k) => Some(hardware(k)),
        (Backend::Dx12, k) => Some(10 + hardware(k)),
        (_, k) => Some(20 + hardware(k)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_hardware_gl_then_dx12_then_warp() {
        let mut options = [
            (Backend::Dx12, DeviceType::Cpu),          // WARP
            (Backend::Dx12, DeviceType::DiscreteGpu),
            (Backend::Gl, DeviceType::DiscreteGpu),
            (Backend::Vulkan, DeviceType::DiscreteGpu),
        ];
        options.sort_by_key(|(b, k)| rank(*b, *k).unwrap_or(u8::MAX));
        assert_eq!(
            options,
            [
                (Backend::Gl, DeviceType::DiscreteGpu),
                (Backend::Dx12, DeviceType::DiscreteGpu),
                (Backend::Dx12, DeviceType::Cpu),
                (Backend::Vulkan, DeviceType::DiscreteGpu),
            ]
        );
    }

    #[test]
    fn never_software_gl() {
        assert_eq!(rank(Backend::Gl, DeviceType::Cpu), None);
        assert!(rank(Backend::Dx12, DeviceType::Cpu).is_some());
    }

    #[test]
    fn integrated_before_discrete_on_laptops() {
        assert!(rank(Backend::Gl, DeviceType::IntegratedGpu) < rank(Backend::Gl, DeviceType::DiscreteGpu));
        assert!(rank(Backend::Dx12, DeviceType::IntegratedGpu) < rank(Backend::Dx12, DeviceType::DiscreteGpu));
    }
}
