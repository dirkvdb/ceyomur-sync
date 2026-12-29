use std::collections::VecDeque;

use super::transfers::{Transfers, Update};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Connection {
    #[default]
    Idle,
    Connecting,
    Connected,
    Failed,
}

#[derive(Default)]
pub(super) struct Activity {
    pub connection: Connection,
    pub session: Option<async_channel::Sender<super::worker::SessionRequest>>,
    pub live: Option<async_channel::Receiver<image::Frame>>,
    pub close_after_disconnect: bool,
    pub busy: bool,
    pub failed: bool,
    pub status: &'static str,
    pub lines: VecDeque<String>,
    pub transfers: Option<Transfers>,
}

impl Activity {
    pub fn set_connection(&mut self, state: Connection) {
        self.connection = state;
        if state == Connection::Idle {
            self.session = None;
        }
    }

    pub fn begin(&mut self, label: &'static str) -> bool {
        if self.busy {
            return false;
        }
        self.busy = true;
        self.failed = false;
        self.status = label;
        self.lines.clear();
        self.push(format!("{label} started"));
        true
    }

    pub fn push(&mut self, message: String) {
        self.lines.push_front(message);
        self.lines.truncate(200);
    }

    pub fn update_transfers(&mut self, update: Update) {
        match update {
            Update::Queue(names) => self.transfers = Some(Transfers::queued(names)),
            Update::File(index, state) => {
                if let Some(transfers) = &mut self.transfers {
                    transfers.update(index, state);
                }
            }
        }
    }

    pub fn finish(&mut self, result: Result<String, String>) {
        self.live = None;
        self.busy = false;
        self.close_after_disconnect = false;
        self.failed = result.is_err();
        if let Some(transfers) = &mut self.transfers {
            transfers.finish();
        }
        self.connection = if self.session.is_some() {
            Connection::Connected
        } else if self.failed && self.connection == Connection::Connecting {
            Connection::Failed
        } else {
            Connection::Idle
        };
        self.status = if self.failed { "Failed" } else { "Complete" };
        self.push(result.unwrap_or_else(|error| error));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_tracks_sessions_not_cached_results_or_local_errors() {
        let mut activity = Activity::default();
        activity.finish(Err("Local error".into()));
        assert_eq!(activity.connection, Connection::Idle);
        activity.connection = Connection::Connecting;
        activity.finish(Err("No adapter".into()));
        assert_eq!(activity.connection, Connection::Failed);
        activity.connection = Connection::Connected;
        activity.finish(Ok("Scan complete".into()));
        assert_eq!(activity.connection, Connection::Idle);
    }

    #[test]
    fn prevents_overlapping_camera_sessions_until_cleanup_finishes() {
        let mut activity = Activity::default();
        assert!(activity.begin("Sync"));
        assert!(!activity.begin("Setup"));
        assert_eq!(activity.status, "Sync");
        activity.finish(Err("No adapter".into()));
        assert_eq!(activity.lines.front().unwrap(), "No adapter");
        assert!(activity.begin("Setup"));
        activity.finish(Ok("Camera saved".into()));
        assert!(!activity.busy);
        assert_eq!(activity.lines.front().unwrap(), "Camera saved");
    }
}
