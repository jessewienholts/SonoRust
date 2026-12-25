//! The sound devices Windows knows about.

use windows::Win32::{
    Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
    Media::Audio::{
        DEVICE_STATE_ACTIVE, EDataFlow, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eRender,
    },
    System::Com::{
        CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ,
        StructuredStorage::{PropVariantClear, PropVariantToStringAlloc},
    },
};

use super::{Com, describe};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Speakers and headphones.
    Output,
    /// Microphones and line inputs.
    Input,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// Windows' id for it, which stays the same between runs.
    pub id: String,
    pub name: String,
}

pub(crate) fn enumerator() -> windows_core::Result<IMMDeviceEnumerator> {
    // SAFETY: COM is initialised on this thread by the caller.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

fn flow(direction: Direction) -> EDataFlow {
    match direction {
        Direction::Output => eRender,
        Direction::Input => eCapture,
    }
}

/// A device by its id, or the default one for `direction`.
pub(crate) fn device(id: Option<&str>, direction: Direction) -> windows_core::Result<IMMDevice> {
    let enumerator = enumerator()?;
    // SAFETY: plain COM calls on a live enumerator; the id string outlives the call.
    unsafe {
        match id {
            Some(id) => {
                let wide: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
                enumerator.GetDevice(windows_core::PCWSTR(wide.as_ptr()))
            }
            None => enumerator.GetDefaultAudioEndpoint(flow(direction), windows::Win32::Media::Audio::eConsole),
        }
    }
}

fn take_string(text: windows_core::PWSTR) -> String {
    // SAFETY: the string was allocated by COM for us; it is read once and freed.
    unsafe {
        let value = text.to_string().unwrap_or_default();
        CoTaskMemFree(Some(text.0 as *const _));
        value
    }
}

fn describe_device(device: &IMMDevice) -> windows_core::Result<Device> {
    // SAFETY: COM calls on a live device; the PROPVARIANT is cleared after use.
    unsafe {
        let id = take_string(device.GetId()?);
        let store = device.OpenPropertyStore(STGM_READ)?;
        let mut value = store.GetValue(&PKEY_Device_FriendlyName)?;
        let name = PropVariantToStringAlloc(&value).map(take_string).unwrap_or_default();
        let _ = PropVariantClear(&mut value);
        Ok(Device { name: if name.is_empty() { id.clone() } else { name }, id })
    }
}

/// The devices that are plugged in and turned on, in Windows' order.
pub fn devices(direction: Direction) -> Result<Vec<Device>, String> {
    let _com = Com::init();
    let list = || -> windows_core::Result<Vec<Device>> {
        // SAFETY: COM calls on objects this function holds.
        unsafe {
            let collection = enumerator()?.EnumAudioEndpoints(flow(direction), DEVICE_STATE_ACTIVE)?;
            let mut found = Vec::new();
            for index in 0..collection.GetCount()? {
                match describe_device(&collection.Item(index)?) {
                    Ok(device) => found.push(device),
                    Err(error) => tracing::debug!(error = %describe(&error), "skipping a device"),
                }
            }
            Ok(found)
        }
    };
    list().map_err(|e| describe(&e))
}
