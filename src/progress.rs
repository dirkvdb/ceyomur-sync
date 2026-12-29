use std::io::{self, IsTerminal, Read, Write};
use std::sync::{Mutex, MutexGuard, PoisonError};

use kdam::{BarExt, Column, RichProgress, tqdm};

pub(crate) trait TransferProgress {
    fn queued<'a>(&mut self, _names: impl Iterator<Item = &'a str>) {}
    fn started(&mut self, _index: usize) {}
    fn copy(
        &mut self,
        index: usize,
        name: &str,
        size: Option<u64>,
        reader: impl Read,
        writer: impl Write,
    ) -> io::Result<u64>;
    fn finished(&mut self, _index: usize, _result: &anyhow::Result<bool>) {}
}

pub(crate) struct Progress {
    terminal: bool,
    active: Mutex<Option<RichProgress>>,
}

impl Progress {
    pub(crate) fn new() -> Self {
        let terminal = io::stderr().is_terminal();
        kdam::term::init(terminal);
        Self {
            terminal,
            active: Mutex::new(None),
        }
    }

    pub(crate) fn suspend(&self, log: impl FnOnce()) {
        let mut active = self.lock();
        if let Some(bar) = active.as_mut() {
            clear_line(bar);
            log();
            let _ = bar.refresh();
        } else {
            log();
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<RichProgress>> {
        self.active.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl TransferProgress for &Progress {
    fn copy(
        &mut self,
        _index: usize,
        name: &str,
        size: Option<u64>,
        mut reader: impl Read,
        mut writer: impl Write,
    ) -> io::Result<u64> {
        if !self.terminal {
            return io::copy(&mut reader, &mut writer);
        }

        {
            let mut active = self.lock();
            let mut bar = transfer_bar(name, size);
            let _ = bar.refresh();
            *active = Some(bar);
        }
        let result = copy_with_progress(reader, writer, |written| {
            if let Some(bar) = self.lock().as_mut() {
                let _ = bar.update_to(bar.pb.counter.saturating_add(written));
            }
        });
        if let Some(mut bar) = self.lock().take() {
            clear_line(&mut bar);
        }
        result
    }
}

pub(crate) fn copy_with_progress(
    mut reader: impl Read,
    writer: impl Write,
    update: impl FnMut(usize),
) -> io::Result<u64> {
    io::copy(&mut reader, &mut TransferWriter { writer, update })
}

struct TransferWriter<W, F> {
    writer: W,
    update: F,
}

impl<W: Write, F: FnMut(usize)> Write for TransferWriter<W, F> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let written = self.writer.write(buf)?;
        (self.update)(written);
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}

fn clear_line(bar: &mut RichProgress) {
    // Erase in place so the next log does not wrap at the right margin.
    let _ = bar.pb.writer.print(b"\r\x1b[2K");
}

fn transfer_bar(name: &str, size: Option<u64>) -> RichProgress {
    let total = size
        .and_then(|size| usize::try_from(size).ok())
        .unwrap_or_default();
    let mut columns = vec![Column::Text(format!("↓ {name}:"))];
    if total > 0 {
        columns.extend([Column::Percentage(0), Column::Animation, Column::CountTotal]);
    } else {
        columns.extend([Column::Animation, Column::Count]);
    }
    columns.push(Column::Rate);
    RichProgress::new(
        tqdm!(
            total = total,
            ncols = 16,
            unit_scale = true,
            unit_divisor = 1024,
            unit = "B",
            inverse_unit = false
        ),
        columns,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_filename_and_scaled_counts_for_known_and_unknown_sizes() {
        let mut known = transfer_bar("known.mp4", Some(10 * 1024 * 1024));
        known.pb.counter = 4 * 1024 * 1024;
        let known = known.render();
        assert!(known.contains("known.mp4:") && known.contains("40%"));
        assert!(known.contains("4.00M/10.0M") && !known.contains(" bytes"));

        let mut unknown = transfer_bar("unknown.mp4", None);
        unknown.pb.counter = 4 * 1024 * 1024;
        let unknown = unknown.render();
        assert!(unknown.contains("unknown.mp4:") && unknown.contains("4.00M"));
        assert!(!unknown.contains(" bytes"));
        assert!(!unknown.contains('%'));
    }
}
