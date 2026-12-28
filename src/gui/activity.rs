use std::collections::VecDeque;

#[derive(Default)]
pub(super) struct Activity {
    pub busy: bool,
    pub failed: bool,
    pub status: &'static str,
    pub lines: VecDeque<String>,
}

impl Activity {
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

    pub fn finish(&mut self, result: Result<String, String>) {
        self.busy = false;
        self.failed = result.is_err();
        self.status = if self.failed { "Failed" } else { "Complete" };
        self.push(result.unwrap_or_else(|error| error));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
