//! What can go wrong, in words: no type of `ash`'s crosses the crate's interface (ADR-0203).

use std::fmt;

use ash::vk;

/// Why the renderer could not do what it was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderError {
    /// No Vulkan loader, `libvulkan.so.1`, or one that cannot be loaded: why.
    NoLoader(String),
    /// The validation layer was asked for and is not installed.
    NoValidation,
    /// The device cannot draw for Yuna: what it lacks.
    Lacking(&'static str),
    /// Every image of the canvas is still being drawn: none is free for another frame.
    Busy,
    /// A canvas made by another renderer.
    Foreign,
    /// The frame's image was drawn again since: its pixels are another frame's.
    Redrawn,
    /// The list's size is not the canvas's: both, as width and height.
    WrongSize {
        /// The list's.
        list: (u32, u32),
        /// The canvas's.
        canvas: (u32, u32),
    },
    /// An image larger than the device draws, or of no pixel.
    BadSize {
        /// The width asked for.
        width: u32,
        /// The height asked for.
        height: u32,
        /// The longest side the device draws.
        longest: u32,
    },
    /// A client's dmabuf that is not imported: why.
    Refused(&'static str),
    /// The list asks for a colour step the renderer does not have yet: which.
    Unsupported(&'static str),
    /// The device or the system has no memory left for it.
    OutOfMemory,
    /// The GPU was reset or went away: this renderer draws nothing more.
    DeviceLost,
    /// The GPU did not finish in the time given.
    TimedOut,
    /// Another failure of Vulkan's: the step that failed, and Vulkan's code.
    Vulkan {
        /// What was asked of Vulkan.
        step: &'static str,
        /// Its `VkResult`.
        code: i32,
    },
}

impl RenderError {
    /// `result`, met at `step`.
    pub(crate) fn at(step: &'static str) -> impl Fn(vk::Result) -> RenderError {
        move |result| match result {
            vk::Result::ERROR_DEVICE_LOST => RenderError::DeviceLost,
            vk::Result::ERROR_OUT_OF_HOST_MEMORY
            | vk::Result::ERROR_OUT_OF_DEVICE_MEMORY
            | vk::Result::ERROR_TOO_MANY_OBJECTS => RenderError::OutOfMemory,
            vk::Result::TIMEOUT => RenderError::TimedOut,
            other => RenderError::Vulkan {
                step,
                code: other.as_raw(),
            },
        }
    }
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RenderError::NoLoader(why) => write!(f, "cannot load Vulkan (libvulkan.so.1): {why}"),
            RenderError::NoValidation => {
                write!(f, "Vulkan's validation layer is not installed")
            }
            RenderError::Lacking(what) => write!(f, "the device lacks {what}"),
            RenderError::Busy => write!(f, "every image of the canvas is still being drawn"),
            RenderError::Foreign => write!(f, "a canvas of another renderer"),
            RenderError::Redrawn => write!(f, "the frame's image was drawn again since"),
            RenderError::WrongSize { list, canvas } => write!(
                f,
                "a list of {} by {} pixels for a canvas of {} by {}",
                list.0, list.1, canvas.0, canvas.1
            ),
            RenderError::BadSize {
                width,
                height,
                longest,
            } => write!(
                f,
                "an image of {width} by {height} pixels, where the device draws from 1 to {longest} \
                 a side"
            ),
            RenderError::Refused(why) => write!(f, "the buffer is refused: {why}"),
            RenderError::Unsupported(what) => write!(f, "the renderer does not do {what} yet"),
            RenderError::OutOfMemory => write!(f, "no memory left on the device or the system"),
            RenderError::DeviceLost => write!(f, "the GPU was reset or went away"),
            RenderError::TimedOut => write!(f, "the GPU did not finish in time"),
            RenderError::Vulkan { step, code } => {
                write!(f, "Vulkan failed to {step}: VkResult {code}")
            }
        }
    }
}

impl std::error::Error for RenderError {}
