use std::{ffi::CStr, ops::Deref};

use ash::{ext, khr, vk};
use raw_window_handle::RawWindowHandle;

use super::surface;
use crate::error::GpuError;

pub(super) const MINIMUM_API: u32 = vk::API_VERSION_1_1;
// the newest version used, where the device has it
const TARGET_API: u32 = vk::API_VERSION_1_3;

pub(crate) struct Instance {
    entry: ash::Entry,
    raw: ash::Instance,
    surfaces: khr::surface::Instance,
    has_debug_utils: bool,
}

impl Instance {
    pub(super) fn new(window: RawWindowHandle) -> Result<Self, GpuError> {
        let entry = load_entry()?;
        let found = unsafe { entry.try_enumerate_instance_version() }?.unwrap_or(vk::API_VERSION_1_0);
        if found < MINIMUM_API {
            return Err(GpuError::InstanceTooOld { found });
        }

        let mut extensions = vec![
            khr::surface::NAME,
            khr::get_surface_capabilities2::NAME,
            khr::get_physical_device_properties2::NAME,
            surface::extension(window)?,
        ];
        let available = unsafe { entry.enumerate_instance_extension_properties(None) }?;
        for name in &extensions {
            if !has_extension(&available, name) {
                return Err(GpuError::MissingInstanceExtension(name.to_string_lossy().into_owned()));
            }
        }

        let has_debug_utils = has_extension(&available, ext::debug_utils::NAME);
        if has_debug_utils {
            extensions.push(ext::debug_utils::NAME);
        }

        let pointers = extensions.iter().map(|name| name.as_ptr()).collect::<Vec<_>>();

        let app_info = vk::ApplicationInfo::default()
            .application_name(c"rmd")
            .application_version(vk::make_api_version(0, 0, 0, 0))
            .engine_name(c"gir")
            .engine_version(vk::make_api_version(0, 0, 0, 0))
            .api_version(TARGET_API);

        let create_info = vk::InstanceCreateInfo::default()
            .application_info(&app_info)
            .enabled_extension_names(&pointers);

        let raw = match unsafe { entry.create_instance(&create_info, None) } {
            Ok(raw) => raw,
            Err(vk::Result::ERROR_INCOMPATIBLE_DRIVER) => return Err(GpuError::InstanceTooOld { found }),
            Err(e) => return Err(e.into()),
        };
        let surfaces = khr::surface::Instance::new(&entry, &raw);

        Ok(Self {
            entry,
            raw,
            surfaces,
            has_debug_utils,
        })
    }

    pub(super) fn entry(&self) -> &ash::Entry {
        &self.entry
    }

    pub(super) fn surfaces(&self) -> &khr::surface::Instance {
        &self.surfaces
    }

    pub(super) fn has_debug_utils(&self) -> bool {
        self.has_debug_utils
    }
}

impl Deref for Instance {
    type Target = ash::Instance;

    fn deref(&self) -> &ash::Instance {
        &self.raw
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        unsafe { self.raw.destroy_instance(None) };
    }
}

pub(super) fn has_extension(extensions: &[vk::ExtensionProperties], name: &CStr) -> bool {
    extensions
        .iter()
        .filter_map(|extension| extension.extension_name_as_c_str().ok())
        .any(|extension| extension == name)
}

fn load_entry() -> Result<ash::Entry, GpuError> {
    unsafe { ash::Entry::load() }.or_else(load_fallback)
}

#[cfg(not(target_os = "macos"))]
fn load_fallback(error: ash::LoadingError) -> Result<ash::Entry, GpuError> {
    Err(GpuError::Loader(error.to_string()))
}

#[cfg(target_os = "macos")]
fn load_fallback(error: ash::LoadingError) -> Result<ash::Entry, GpuError> {
    use std::{
        env,
        path::{Path, PathBuf},
    };

    // dyld only searches DYLD_LIBRARY_PATH and /usr/lib for a bare library name.
    let sdk = env::var_os("VULKAN_SDK").map(|sdk| Path::new(&sdk).join("lib/libvulkan.dylib"));
    let paths = sdk
        .into_iter()
        .chain(["/usr/local/lib/libvulkan.dylib", "/opt/homebrew/lib/libvulkan.dylib"].map(PathBuf::from));
    for path in paths {
        if let Ok(entry) = unsafe { ash::Entry::load_from(&path) } {
            return Ok(entry);
        }
    }

    Err(GpuError::Loader(format!(
        "{error}; install the Vulkan SDK with KosmicKrisp and source its setup-env.sh"
    )))
}
