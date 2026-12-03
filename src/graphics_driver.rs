//! Tell players whose graphics driver is old how to update it.
//!
//! The drivers in use come from the Vulkan loader itself, so one that is not in use is never
//! reported. Each platform decides what "old" means for its drivers and what to tell the player
//! (`linux`: Mesa and NVIDIA, `windows`: NVIDIA, AMD and Intel). A dismissal is kept for that
//! driver release only.
use crate::{DriverStep, GraphicsDriver, MainWindow, home};
use ash::{Entry, vk};
use serde_json::json;
use slint::{ComponentHandle, ModelRc, VecModel};
use std::{path::PathBuf, thread};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(any(windows, test))]
mod windows;

/// The releases the player dismissed, newest last. (The first version kept only one, in `dismissedGraphicsDriver`.)
const DISMISSED: &str = "dismissedGraphicsDrivers";
const DISMISSED_FIRST: &str = "dismissedGraphicsDriver";

fn dismissed(root: &std::path::Path) -> Vec<String> {
    let settings = home::settings(root).unwrap_or_default();
    let mut keys: Vec<String> = settings[DISMISSED]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|k| k.as_str().map(str::to_owned))
        .collect();
    keys.extend(settings[DISMISSED_FIRST].as_str().map(str::to_owned));
    keys
}

/// A GPU the Vulkan loader found, with what its driver says of itself.
struct Gpu {
    /// The PCI vendor: 0x10de NVIDIA, 0x1002 AMD, 0x8086 Intel. Only Windows asks.
    #[cfg_attr(not(windows), allow(dead_code))]
    vendor: u32,
    /// The PCI device, which tells one card of a vendor from another. Only Windows asks.
    #[cfg_attr(not(windows), allow(dead_code))]
    device: u32,
    /// Whether it is NVIDIA's own driver. Only Linux asks.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    nvidia_proprietary: bool,
    /// "Mesa 25.0.7-0ubuntu0.24.04.2", or "570.153.02" for NVIDIA's own driver. Only Linux asks.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    info: String,
}

/// One part of the instructions. The text is translated by the dialog.
struct Step {
    title: &'static str,
    note: &'static str,
    command: String,
    undo: String,
}

/// What to show the player.
struct Report {
    /// "Mesa 25.0", as the player would say it.
    name: String,
    /// What a dismissal remembers.
    key: String,
    /// The player's system, "Ubuntu 24.04 LTS".
    system: String,
    steps: Vec<Step>,
}

/// Every GPU the Vulkan loader hands the game: none when there is no loader.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
fn gpus() -> Vec<Gpu> {
    #[cfg(all(debug_assertions, target_os = "linux"))]
    if let Some(fake) = std::env::var_os("LONGSHOT_FAKE_GRAPHICS_DRIVER") {
        // "Mesa 24.0" or "NVIDIA 535.183.01".
        let fake = fake.to_string_lossy();
        let nvidia = fake.strip_prefix("NVIDIA ");
        return vec![Gpu {
            vendor: 0,
            device: 0,
            nvidia_proprietary: nvidia.is_some(),
            info: nvidia.unwrap_or(&fake).to_owned(),
        }];
    }
    // The loader is optional. No device or window is created; the instance outlives every handle read.
    unsafe {
        let Ok(entry) = Entry::load() else {
            return Vec::new();
        };
        let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_3);
        let config = vk::InstanceCreateInfo::default().application_info(&app);
        let Ok(instance) = entry.create_instance(&config, None) else {
            return Vec::new();
        };
        let mut found = Vec::new();
        for device in instance.enumerate_physical_devices().unwrap_or_default() {
            let mut driver = vk::PhysicalDeviceDriverProperties::default();
            let mut props = vk::PhysicalDeviceProperties2::default().push_next(&mut driver);
            instance.get_physical_device_properties2(device, &mut props);
            let props = props.properties;
            // A Vulkan 1.2 device is needed to ask for its driver; the software rasterizer is not a GPU.
            if props.api_version < vk::API_VERSION_1_2
                || props.device_type == vk::PhysicalDeviceType::CPU
            {
                continue;
            }
            found.push(Gpu {
                vendor: props.vendor_id,
                device: props.device_id,
                nvidia_proprietary: driver.driver_id == vk::DriverId::NVIDIA_PROPRIETARY,
                info: driver
                    .driver_info_as_c_str()
                    .ok()
                    .and_then(|info| info.to_str().ok())
                    .unwrap_or_default()
                    .to_owned(),
            });
        }
        instance.destroy_instance(None);
        found
    }
}

#[cfg(target_os = "linux")]
fn find(gpus: &[Gpu], dismissed: &[&str]) -> Option<Report> {
    linux::find(gpus, chrono::Local::now().date_naive(), dismissed)
}
#[cfg(windows)]
fn find(gpus: &[Gpu], dismissed: &[&str]) -> Option<Report> {
    windows::find(gpus, chrono::Local::now().date_naive(), dismissed)
}
#[cfg(not(any(windows, target_os = "linux")))]
fn find(_: &[Gpu], _: Option<&str>) -> Option<Report> {
    None
}

/// Slint takes a font's name, not "monospace": the first of these this PC has.
fn mono_family() -> String {
    use slint::fontique_012::shared_collection;
    const NAMES: [&str; 9] = [
        "Cascadia Mono",
        "Consolas",
        "JetBrains Mono",
        "DejaVu Sans Mono",
        "Liberation Mono",
        "Noto Sans Mono",
        "Menlo",
        "SF Mono",
        "Courier New",
    ];
    let mut fonts = shared_collection();
    NAMES
        .into_iter()
        .find(|name| fonts.family_by_name(name).is_some())
        .unwrap_or("monospace")
        .to_owned()
}

pub fn bind(ui: &MainWindow, root: PathBuf) {
    ui.global::<crate::Typography>()
        .set_mono_family(mono_family().into());
    let weak = ui.as_weak();
    let settings_root = root.clone();
    ui.global::<GraphicsDriver>().on_dismiss(move || {
        let key = weak
            .upgrade()
            .map(|ui| ui.global::<GraphicsDriver>().get_key())
            .unwrap_or_default();
        // A setting that cannot be saved only means the banner returns next time.
        let mut keys = dismissed(&settings_root);
        if !keys.contains(&key.to_string()) {
            keys.push(key.to_string());
        }
        let _ = home::patch_settings(&settings_root, &json!({ DISMISSED: keys }));
    });
    let weak = ui.as_weak();
    thread::spawn(move || {
        let dismissed = dismissed(&root);
        let dismissed: Vec<&str> = dismissed.iter().map(String::as_str).collect();
        let Some(report) = find(&gpus(), &dismissed) else {
            return;
        };
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = weak.upgrade() else { return };
            let state = ui.global::<GraphicsDriver>();
            state.set_name(report.name.into());
            state.set_key(report.key.into());
            state.set_system(report.system.into());
            state.set_steps(ModelRc::new(VecModel::from(
                report
                    .steps
                    .into_iter()
                    .map(|s| DriverStep {
                        title: s.title.into(),
                        note: s.note.into(),
                        command: s.command.into(),
                        undo: s.undo.into(),
                    })
                    .collect::<Vec<_>>(),
            )));
            state.set_offered(true);
        });
    });
}
