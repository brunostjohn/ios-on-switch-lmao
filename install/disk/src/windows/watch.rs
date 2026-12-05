// SPDX-License-Identifier: GPL-3.0-or-later
use std::ffi::c_void;
use std::mem::size_of;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::null_mut;

use super::ffi::from_wide;
use crate::WatchEvent;
use crate::error::{Error, Result};

type EventCallback = Box<dyn Fn(WatchEvent) + Send + Sync>;

#[repr(C)]
#[derive(Clone, Copy)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

// Mirrors CM_NOTIFY_FILTER from <cfgmgr32.h>: 16-byte header + 400-byte union (WCHAR InstanceId[200]).
#[repr(C)]
struct CmNotifyFilter {
    cb_size: u32,
    flags: u32,
    filter_type: u32,
    reserved: u32,
    class_guid: Guid,
    _union_pad: [u8; 400 - size_of::<Guid>()],
}

const CR_SUCCESS: u32 = 0;
const CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE: u32 = 0;
const CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL: u32 = 0;
const CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL: u32 = 1;

const GUID_DEVINTERFACE_DISK: Guid = Guid {
    data1: 0x53f5_6307,
    data2: 0xb6bf,
    data3: 0x11d0,
    data4: [0x94, 0xf2, 0x00, 0xa0, 0xc9, 0x1e, 0xfb, 0x8b],
};

const GUID_DEVINTERFACE_VOLUME: Guid = Guid {
    data1: 0x53f5_630d,
    data2: 0xb6bf,
    data3: 0x11d0,
    data4: [0x94, 0xf2, 0x00, 0xa0, 0xc9, 0x1e, 0xfb, 0x8b],
};

type CmNotifyCallback = unsafe extern "system" fn(
    notify: *mut c_void,
    context: *const c_void,
    action: u32,
    event_data: *const u8,
    event_data_size: u32,
) -> u32;

#[link(name = "cfgmgr32")]
unsafe extern "system" {
    fn CM_Register_Notification(
        filter: *const CmNotifyFilter,
        context: *const c_void,
        callback: CmNotifyCallback,
        notify_context: *mut *mut c_void,
    ) -> u32;
    fn CM_Unregister_Notification(notify_context: *mut c_void) -> u32;
}

struct WatchContext {
    on_event: EventCallback,
}

pub(crate) struct Watcher {
    disk_handle: *mut c_void,
    volume_handle: *mut c_void,
    context: *mut WatchContext,
}

// SAFETY: CM_Unregister_Notification blocks until every in-flight callback returns before `context` is freed.
unsafe impl Send for Watcher {}
unsafe impl Sync for Watcher {}

pub(crate) fn watch(on_event: EventCallback) -> Result<Watcher> {
    let context = Box::into_raw(Box::new(WatchContext { on_event }));
    let disk_handle = match register_interface(GUID_DEVINTERFACE_DISK, context) {
        Ok(h) => h,
        Err(e) => {
            unsafe { drop(Box::from_raw(context)) };
            return Err(e);
        }
    };
    let volume_handle = match register_interface(GUID_DEVINTERFACE_VOLUME, context) {
        Ok(h) => h,
        Err(e) => {
            unsafe {
                CM_Unregister_Notification(disk_handle);
                drop(Box::from_raw(context));
            }
            return Err(e);
        }
    };
    Ok(Watcher {
        disk_handle,
        volume_handle,
        context,
    })
}

fn register_interface(class_guid: Guid, context: *mut WatchContext) -> Result<*mut c_void> {
    let filter = CmNotifyFilter {
        cb_size: size_of::<CmNotifyFilter>() as u32,
        flags: 0,
        filter_type: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
        reserved: 0,
        class_guid,
        _union_pad: [0u8; 400 - size_of::<Guid>()],
    };
    let mut handle: *mut c_void = null_mut();
    let cr = unsafe { CM_Register_Notification(&filter, context.cast(), on_pnp_event, &mut handle) };
    if cr != CR_SUCCESS {
        return Err(Error::os("CM_Register_Notification", format!("CONFIGRET {cr:#x}")));
    }
    Ok(handle)
}

impl Drop for Watcher {
    fn drop(&mut self) {
        unsafe {
            CM_Unregister_Notification(self.volume_handle);
            CM_Unregister_Notification(self.disk_handle);
            drop(Box::from_raw(self.context));
        }
    }
}

unsafe extern "system" fn on_pnp_event(
    _notify: *mut c_void,
    context: *const c_void,
    action: u32,
    event_data: *const u8,
    event_data_size: u32,
) -> u32 {
    let sym_link = decode_symbolic_link(event_data, event_data_size);
    let event = match action {
        CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL => WatchEvent::Appeared(sym_link),
        CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL => WatchEvent::Disappeared(sym_link),
        _ => return 0,
    };
    let ctx = unsafe { &*context.cast::<WatchContext>() };
    let _ = catch_unwind(AssertUnwindSafe(|| (ctx.on_event)(event)));
    0
}

fn decode_symbolic_link(event_data: *const u8, event_data_size: u32) -> Option<String> {
    const HEADER_BYTES: usize = 8 + size_of::<Guid>();
    let len = event_data_size as usize;
    if event_data.is_null() || len < HEADER_BYTES + 2 {
        return None;
    }
    let slice = unsafe { std::slice::from_raw_parts(event_data.add(HEADER_BYTES), len - HEADER_BYTES) };
    let units: Vec<u16> = slice
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    let text = from_wide(&units);
    (!text.is_empty()).then_some(text)
}
