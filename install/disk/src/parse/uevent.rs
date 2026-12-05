// SPDX-License-Identifier: GPL-3.0-or-later
use crate::WatchEvent;

pub fn parse_uevent(packet: &[u8]) -> Option<WatchEvent> {
    let mut action = None;
    let mut subsystem = None;
    let mut devname = None;

    for field in packet.split(|&b| b == 0) {
        let Ok(text) = std::str::from_utf8(field) else {
            continue;
        };
        if let Some(val) = text.strip_prefix("ACTION=") {
            action = Some(val);
        } else if let Some(val) = text.strip_prefix("SUBSYSTEM=") {
            subsystem = Some(val);
        } else if let Some(val) = text.strip_prefix("DEVNAME=") {
            if !val.is_empty() {
                devname = Some(val.to_owned());
            }
        }
    }

    if subsystem != Some("block") {
        return None;
    }

    match action? {
        "add" => Some(WatchEvent::Appeared(devname)),
        "remove" => Some(WatchEvent::Disappeared(devname)),
        "change" => Some(WatchEvent::Changed(devname)),
        _ => None,
    }
}
