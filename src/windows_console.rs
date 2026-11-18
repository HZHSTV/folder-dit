//! Keep terminal launches usable without allocating a console for desktop launches.

use windows_sys::Win32::Storage::FileSystem::{
    FILE_TYPE_CHAR, FILE_TYPE_DISK, FILE_TYPE_PIPE, GetFileType,
};
use windows_sys::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AttachConsole, GetConsoleMode, GetStdHandle, STD_ERROR_HANDLE,
    STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
};

pub(crate) fn attach_parent() {
    // SAFETY: These process-local APIs run before any workers or Rust stdio use.
    // The inherited handles remain owned by the process; none are closed here.
    unsafe {
        let redirected = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE].map(|kind| {
            let handle = GetStdHandle(kind);
            let mut mode = 0;
            let preserve = matches!(
                GetFileType(handle),
                FILE_TYPE_DISK | FILE_TYPE_PIPE | FILE_TYPE_CHAR
            ) && GetConsoleMode(handle, &mut mode) == 0;
            (kind, handle, preserve)
        });
        // Explorer has no console, so this simply fails for normal app launches.
        // Never allocate a new console or hide the user's existing terminal.
        if AttachConsole(ATTACH_PARENT_PROCESS) != 0 {
            // Attaching can replace standard handles. Keep IPC pipes and CLI
            // redirection intact, including NUL, while filling missing handles.
            for (kind, handle, preserve) in redirected {
                if preserve {
                    SetStdHandle(kind, handle);
                }
            }
        }
    }
}
