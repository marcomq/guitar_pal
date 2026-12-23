//! The connection to a paired phone or Mac, for `remote.gd`. Only with the feature `share`.

use godot::prelude::*;
use guitar_pal::LoopStatus;
use guitar_pal::remote::{self, Remote};

use crate::GuitarNode;

#[godot_api(secondary)]
impl GuitarNode {
    #[func]
    fn remote_init(&mut self, path: GString) -> GString {
        match Remote::new(path.to_string().into()) {
            Ok(r) => {
                if let Some(g) = &self.guitar {
                    r.attach(g);
                }
                self.remote = Some(r);
                GString::new()
            }
            Err(e) => GString::from(&e.to_string()),
        }
    }

    #[func]
    fn remote_action(&mut self, action: GString, arg: GString, value: i32) -> GString {
        let Some(remote) = self.remote.as_mut() else { return "Remote unavailable".into() };
        let action = action.to_string();
        let result = remote.action(&action, &arg.to_string(), value);
        if let Some(g) = &self.guitar {
            remote.attach(g);
            if result.is_ok()
                && action == "share"
                && value != 0
                && let Some(slot) = g.loop_state().playing
            {
                remote.event(&LoopStatus::Playing { slot });
            }
        }
        result.err().map(|e| GString::from(&e.to_string())).unwrap_or_default()
    }

    #[func]
    fn replay_shared_part(&self, slot: i64) {
        if let Some(remote) = &self.remote
            && let Ok(slot) = usize::try_from(slot)
        {
            remote.event(&LoopStatus::Playing { slot });
        }
    }

    #[func]
    fn remote_status(&self) -> GString {
        self.remote.as_ref().map(|r| GString::from(&r.status())).unwrap_or_default()
    }

    #[func]
    fn pairing_qr(&self, code: GString) -> PackedByteArray {
        remote::qr(&code.to_string()).as_slice().into()
    }

    #[func]
    fn pairing_scan(&self, width: i32, pixels: PackedByteArray) -> GString {
        GString::from(&remote::scan(width as usize, pixels.as_slice()).unwrap_or_default())
    }
}
