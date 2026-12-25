//! The Vulkan loader and its instance, the devices it lists, and the validation layer's messages.

#![expect(
    unsafe_code,
    reason = "every call of Vulkan's is unsafe, and the validation layer calls back through a raw pointer"
)]

use std::ffi::{CStr, c_void};
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use ash::{ext, vk};
use yuna_types::DeviceId;

use crate::error::RenderError;

/// The oldest Vulkan Yuna draws with: 1.3 has dynamic rendering, synchronisation 2 and, since 1.2,
/// timeline semaphores.
const VERSION: u32 = vk::API_VERSION_1_3;

const VALIDATION_LAYER: &CStr = c"VK_LAYER_KHRONOS_validation";

/// The most validation messages kept: a fault met at each frame must not grow without end.
const MESSAGES: usize = 64;

/// What a device is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeviceKind {
    /// The processor, through Mesa's lavapipe.
    Processor,
    /// A graphics card.
    Discrete,
    /// A GPU inside the processor's package.
    Integrated,
    /// Another: a virtual machine's.
    Other,
}

/// A device Vulkan lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    /// Its name, as its driver gives it.
    pub name: String,
    /// What it is.
    pub kind: DeviceKind,
    /// What names it: a GPU is listed only if it has a render node.
    pub id: DeviceId,
    /// Its place in Vulkan's list.
    pub(crate) index: usize,
}

/// Vulkan, loaded: where the devices are listed, and what every renderer opens on.
#[derive(Clone)]
pub struct Vulkan {
    pub(crate) shared: Arc<Instance>,
}

impl fmt::Debug for Vulkan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Vulkan").finish_non_exhaustive()
    }
}

/// The instance, alive while anything made from it is.
pub(crate) struct Instance {
    /// Held, never read: it keeps the loader's library mapped, where the functions live.
    _entry: ash::Entry,
    pub(crate) instance: ash::Instance,
    validation: Option<Validation>,
}

struct Validation {
    utils: ext::debug_utils::Instance,
    messenger: vk::DebugUtilsMessengerEXT,
    /// Boxed: its address, which the layer holds, never moves.
    messages: Box<Messages>,
}

type Messages = Mutex<Vec<String>>;

impl Vulkan {
    /// Loads Vulkan's loader and starts it; with `validation`, its validation layer checks each
    /// call, slowly, for tests ([`Vulkan::validation_messages`]).
    pub fn load(validation: bool) -> Result<Vulkan, RenderError> {
        // SAFETY: this maps the system's Vulkan loader, a library made to be loaded so, and runs its
        // initialisers, which ask nothing of the caller.
        let entry = unsafe { ash::Entry::load() }
            .map_err(|error| RenderError::NoLoader(error.to_string()))?;
        let mut layers = Vec::new();
        let mut extensions = Vec::new();
        if validation {
            // SAFETY: the entry's functions are loaded; the call fills a vector it sizes.
            let available = unsafe { entry.enumerate_instance_layer_properties() }
                .map_err(RenderError::at("list the layers"))?;
            if !available
                .iter()
                .any(|layer| layer.layer_name_as_c_str() == Ok(VALIDATION_LAYER))
            {
                return Err(RenderError::NoValidation);
            }
            layers.push(VALIDATION_LAYER.as_ptr());
            extensions.push(ext::debug_utils::NAME.as_ptr());
            extensions.push(ext::layer_settings::NAME.as_ptr());
        }

        let messages: Box<Messages> = Box::default();
        let mut messenger_info = vk::DebugUtilsMessengerCreateInfoEXT::default()
            .message_severity(
                vk::DebugUtilsMessageSeverityFlagsEXT::WARNING
                    | vk::DebugUtilsMessageSeverityFlagsEXT::ERROR,
            )
            .message_type(
                vk::DebugUtilsMessageTypeFlagsEXT::VALIDATION
                    | vk::DebugUtilsMessageTypeFlagsEXT::PERFORMANCE,
            )
            .pfn_user_callback(Some(on_message))
            .user_data(std::ptr::from_ref(messages.as_ref()).cast_mut().cast());
        // Synchronisation is checked too, what shaders read included, which the layer leaves off by
        // default. It misses some waits all the same: between two frames that use one image, before
        // a frame is read back, and memory freed while a frame reads it.
        let on = vk::TRUE;
        let settings = [c"validate_sync", c"syncval_shader_accesses_heuristic"].map(|name| {
            let mut setting = vk::LayerSettingEXT::default()
                .layer_name(VALIDATION_LAYER)
                .setting_name(name)
                .ty(vk::LayerSettingTypeEXT::BOOL32);
            // One boolean, which the builder would count in bytes.
            setting.value_count = 1;
            setting.p_values = std::ptr::from_ref(&on).cast();
            setting
        });
        let mut settings_info = vk::LayerSettingsCreateInfoEXT::default().settings(&settings);

        let application = vk::ApplicationInfo::default()
            .application_name(c"yuna")
            .api_version(VERSION);
        let mut info = vk::InstanceCreateInfo::default()
            .application_info(&application)
            .enabled_layer_names(&layers)
            .enabled_extension_names(&extensions);
        if validation {
            info = info
                .push_next(&mut messenger_info)
                .push_next(&mut settings_info);
        }
        // SAFETY: `info` and all it points at live for the call; the layer was found above, and it
        // brings both extensions. The messages the messenger writes to outlive the instance
        // (`Validation`, dropped after it).
        let instance = unsafe { entry.create_instance(&info, None) }
            .map_err(RenderError::at("start Vulkan"))?;
        let mut shared = Instance {
            _entry: entry,
            instance,
            validation: None,
        };
        if validation {
            let utils = ext::debug_utils::Instance::new(&shared._entry, &shared.instance);
            messenger_info.p_next = std::ptr::null();
            // SAFETY: the instance is alive with its extension on; the messenger's user data is
            // `messages`, kept in `Validation` until after the messenger is destroyed.
            let messenger = unsafe { utils.create_debug_utils_messenger(&messenger_info, None) }
                .map_err(RenderError::at("listen to the validation layer"))?;
            shared.validation = Some(Validation {
                utils,
                messenger,
                messages,
            });
        }
        Ok(Vulkan {
            shared: Arc::new(shared),
        })
    }

    /// The devices it lists that speak Vulkan 1.3 and that Yuna can name, in its order: the
    /// processor, and each GPU with a render node.
    pub fn devices(&self) -> Result<Vec<DeviceInfo>, RenderError> {
        let mut devices = Vec::new();
        for (index, physical) in self.shared.physical_devices()?.into_iter().enumerate() {
            // SAFETY: `physical` comes from this instance, alive; the call fills a structure.
            let properties = unsafe {
                self.shared
                    .instance
                    .get_physical_device_properties(physical)
            };
            if properties.api_version < VERSION {
                continue;
            }
            let kind = match properties.device_type {
                vk::PhysicalDeviceType::CPU => DeviceKind::Processor,
                vk::PhysicalDeviceType::DISCRETE_GPU => DeviceKind::Discrete,
                vk::PhysicalDeviceType::INTEGRATED_GPU => DeviceKind::Integrated,
                _ => DeviceKind::Other,
            };
            let id = match kind {
                DeviceKind::Processor => Some(DeviceId::Processor),
                _ => self.shared.render_node(physical)?,
            };
            let Some(id) = id else {
                continue;
            };
            devices.push(DeviceInfo {
                name: properties
                    .device_name_as_c_str()
                    .unwrap_or(c"unnamed")
                    .to_string_lossy()
                    .into_owned(),
                kind,
                id,
                index,
            });
        }
        Ok(devices)
    }

    /// What the validation layer found wrong so far, the first 64 messages; none when it is off.
    pub fn validation_messages(&self) -> Vec<String> {
        self.shared
            .validation
            .as_ref()
            .map(|validation| {
                validation
                    .messages
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone()
            })
            .unwrap_or_default()
    }
}

impl Instance {
    pub(crate) fn physical_devices(&self) -> Result<Vec<vk::PhysicalDevice>, RenderError> {
        // SAFETY: the instance is alive; the call fills a vector it sizes.
        unsafe { self.instance.enumerate_physical_devices() }
            .map_err(RenderError::at("list the devices"))
    }

    /// The names of `physical`'s extensions, as its driver gives them.
    pub(crate) fn extensions(
        &self,
        physical: vk::PhysicalDevice,
    ) -> Result<Vec<vk::ExtensionProperties>, RenderError> {
        // SAFETY: `physical` comes from this instance, alive; the call fills a vector it sizes.
        unsafe {
            self.instance
                .enumerate_device_extension_properties(physical)
        }
        .map_err(RenderError::at("list a device's extensions"))
    }

    /// `physical`, named by its render node, where its driver tells it has one.
    fn render_node(&self, physical: vk::PhysicalDevice) -> Result<Option<DeviceId>, RenderError> {
        if !has_extension(&self.extensions(physical)?, ext::physical_device_drm::NAME) {
            return Ok(None);
        }
        let mut drm = vk::PhysicalDeviceDrmPropertiesEXT::default();
        let mut properties = vk::PhysicalDeviceProperties2::default().push_next(&mut drm);
        // SAFETY: `physical` comes from this instance, alive; the structure chained is one the
        // device's extension defines.
        unsafe {
            self.instance
                .get_physical_device_properties2(physical, &mut properties);
        }
        Ok((drm.has_render == vk::TRUE)
            .then(|| {
                Some(DeviceId::Gpu {
                    major: u32::try_from(drm.render_major).ok()?,
                    minor: u32::try_from(drm.render_minor).ok()?,
                })
            })
            .flatten())
    }
}

/// Whether `extensions` hold the one named `name`.
pub(crate) fn has_extension(extensions: &[vk::ExtensionProperties], name: &CStr) -> bool {
    extensions
        .iter()
        .any(|extension| extension.extension_name_as_c_str() == Ok(name))
}

impl Drop for Instance {
    fn drop(&mut self) {
        // SAFETY: everything made from the instance holds it through an `Arc`, so nothing is left;
        // the messenger goes before the instance it was made from, and `messages` after both.
        unsafe {
            if let Some(validation) = &self.validation {
                validation
                    .utils
                    .destroy_debug_utils_messenger(validation.messenger, None);
            }
            self.instance.destroy_instance(None);
        }
    }
}

/// Keeps a message of the validation layer's.
///
/// # Safety
///
/// The layer alone calls it: `data` points at the message, valid for the call, and `messages` at
/// the [`Messages`] that [`Vulkan::load`] gave the messenger, alive as long as it.
unsafe extern "system" fn on_message(
    _severity: vk::DebugUtilsMessageSeverityFlagsEXT,
    _kinds: vk::DebugUtilsMessageTypeFlagsEXT,
    data: *const vk::DebugUtilsMessengerCallbackDataEXT<'_>,
    messages: *mut c_void,
) -> vk::Bool32 {
    // SAFETY: this function's contract; a null pointer gives none.
    let (data, messages) = unsafe { (data.as_ref(), messages.cast::<Messages>().as_ref()) };
    if let (Some(data), Some(messages)) = (data, messages) {
        // SAFETY: the layer's strings end in a NUL and are valid for the call; null gives none.
        let text = unsafe { data.message_as_c_str() }.unwrap_or(c"a message with no text");
        let mut messages = messages.lock().unwrap_or_else(PoisonError::into_inner);
        if messages.len() < MESSAGES {
            messages.push(text.to_string_lossy().into_owned());
        }
    }
    vk::FALSE
}
