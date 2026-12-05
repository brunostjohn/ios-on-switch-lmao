// SPDX-License-Identifier: GPL-3.0-or-later
use std::ffi::{CStr, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::NonNull;

use dispatch2::{DispatchQueue, DispatchRetained};
use objc2_core_foundation::{CFArray, CFRetained};
use objc2_disk_arbitration::{
    DADisk, DARegisterDiskAppearedCallback, DARegisterDiskDescriptionChangedCallback,
    DARegisterDiskDisappearedCallback, DASession, DAUnregisterCallback,
};

use crate::WatchEvent;
use crate::error::{Error, Result};

type EventCallback = Box<dyn Fn(WatchEvent) + Send + Sync>;

struct WatchContext {
    on_event: EventCallback,
}

pub(crate) struct Watcher {
    session: CFRetained<DASession>,
    queue: DispatchRetained<DispatchQueue>,
    context: *mut WatchContext,
}

// SAFETY: DiskArbitration invokes callbacks serially on the private dispatch queue,
// and Drop unregisters and drains the queue before freeing `context`.
unsafe impl Send for Watcher {}
unsafe impl Sync for Watcher {}

pub(crate) fn watch(on_event: EventCallback) -> Result<Watcher> {
    let session = unsafe { DASession::new(None) }.ok_or_else(|| Error::os("DiskArbitration", "no session"))?;
    let queue = DispatchQueue::new("com.brunostjohn.switch.disk.watch", None);
    let context = Box::into_raw(Box::new(WatchContext { on_event }));
    let watcher = Watcher {
        session,
        queue,
        context,
    };

    unsafe {
        let ctx = watcher.context.cast::<c_void>();
        DARegisterDiskAppearedCallback(&watcher.session, None, Some(on_appeared), ctx);
        DARegisterDiskDisappearedCallback(&watcher.session, None, Some(on_disappeared), ctx);
        DARegisterDiskDescriptionChangedCallback(&watcher.session, None, None, Some(on_changed), ctx);
        watcher.session.set_dispatch_queue(Some(&watcher.queue));
    }

    Ok(watcher)
}

impl Drop for Watcher {
    fn drop(&mut self) {
        let ctx = self.context.cast::<c_void>();
        let appear = NonNull::new(on_appeared as *mut c_void).expect("function pointer");
        let disappear = NonNull::new(on_disappeared as *mut c_void).expect("function pointer");
        let changed = NonNull::new(on_changed as *mut c_void).expect("function pointer");
        unsafe {
            DAUnregisterCallback(&self.session, appear, ctx);
            DAUnregisterCallback(&self.session, disappear, ctx);
            DAUnregisterCallback(&self.session, changed, ctx);
            self.session.set_dispatch_queue(None);
        }
        // Drain callbacks already queued on the serial queue before freeing `context`.
        self.queue.exec_sync(|| {});
        unsafe {
            drop(Box::from_raw(self.context));
        }
    }
}

fn bsd_name(disk: NonNull<DADisk>) -> Option<String> {
    let name = unsafe { disk.as_ref().bsd_name() };
    if name.is_null() {
        return None;
    }
    let text = unsafe { CStr::from_ptr(name) }.to_string_lossy();
    (!text.is_empty()).then(|| text.into_owned())
}

fn emit(context: *mut c_void, event: WatchEvent) {
    let ctx = unsafe { &*context.cast::<WatchContext>() };
    let _ = catch_unwind(AssertUnwindSafe(|| (ctx.on_event)(event)));
}

unsafe extern "C-unwind" fn on_appeared(disk: NonNull<DADisk>, context: *mut c_void) {
    emit(context, WatchEvent::Appeared(bsd_name(disk)));
}

unsafe extern "C-unwind" fn on_disappeared(disk: NonNull<DADisk>, context: *mut c_void) {
    emit(context, WatchEvent::Disappeared(bsd_name(disk)));
}

unsafe extern "C-unwind" fn on_changed(disk: NonNull<DADisk>, _keys: NonNull<CFArray>, context: *mut c_void) {
    emit(context, WatchEvent::Changed(bsd_name(disk)));
}
