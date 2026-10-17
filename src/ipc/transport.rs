use std::io::{self, BufRead, Write};
use std::sync::mpsc::{Receiver, SyncSender};

pub(super) const MAX_LINE_BYTES: usize = 64 * 1024;
pub(super) enum Input {
    Line(Vec<u8>),
    Eof,
    Failure(String),
}

/// Read only bounded chunks; read_until would allocate without limit for a
/// malformed or hostile host sending a line with no newline.
pub(super) fn read_input(mut reader: impl BufRead, sender: SyncSender<Input>) {
    let mut line = Vec::new();
    loop {
        let buffer = match reader.fill_buf() {
            Ok(buffer) => buffer,
            Err(error) => {
                let _ = sender.send(Input::Failure(format!("IPC input failed: {error}")));
                return;
            }
        };
        if buffer.is_empty() {
            if !line.is_empty() && sender.send(Input::Line(line)).is_err() {
                return;
            }
            let _ = sender.send(Input::Eof);
            return;
        }
        let length = buffer
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(buffer.len(), |position| position + 1);
        if line.len() + length > MAX_LINE_BYTES {
            let _ = sender.send(Input::Failure("IPC request exceeds 64 KiB".into()));
            return;
        }
        line.extend_from_slice(&buffer[..length]);
        reader.consume(length);
        if line.last() == Some(&b'\n')
            && sender.send(Input::Line(std::mem::take(&mut line))).is_err()
        {
            return;
        }
    }
}
pub(super) fn write_output(mut writer: impl Write, receiver: Receiver<Vec<u8>>) -> io::Result<()> {
    for line in receiver {
        writer.write_all(&line)?;
        writer.write_all(b"\n")?;
        writer.flush()?;
    }
    Ok(())
}
