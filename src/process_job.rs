use std::{mem::size_of_val, os::windows::io::{FromRawHandle, IntoRawHandle, OwnedHandle}};
use windows::{core::PCWSTR, Win32::System::{JobObjects::*, Threading::GetCurrentProcess}};

pub(crate) fn contain_children() -> windows::core::Result<()> {
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // The unnamed handle is non-inheritable. Assignment before any spawning also
    // covers helpers that start and finish before the editor could track their PID.
    unsafe {
        let job = CreateJobObjectW(None, PCWSTR::null())?;
        let handle = OwnedHandle::from_raw_handle(job.0);
        SetInformationJobObject(job, JobObjectExtendedLimitInformation,
            std::ptr::from_ref(&limits).cast(), size_of_val(&limits) as u32)?;
        AssignProcessToJobObject(job, GetCurrentProcess())?;
        // Windows closes this handle at process exit, including forced termination.
        let _ = handle.into_raw_handle();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, thread, time::{Duration, Instant}};
    use windows::Win32::{
        Foundation::WAIT_OBJECT_0,
        System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
    };

    #[test]
    #[ignore = "requires FFmpeg"]
    fn helpers_stop_on_normal_and_forced_exit() {
        const FIXTURE: &str = "SL_ENVY_TEST_PROCESS_JOB_DIR";
        if let Some(path) = std::env::var_os(FIXTURE).map(std::path::PathBuf::from) {
            contain_children().unwrap();
            let helper = crate::media::background_ffmpeg().args([
                "-v", "error", "-re", "-f", "lavfi", "-i", "anullsrc", "-t", "30", "-f", "null", "-",
            ]).spawn().unwrap();
            fs::write(path.join("helper"), helper.id().to_string()).unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while !path.join("exit").exists() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(20));
            }
            std::process::exit(0);
        }

        for force in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mut app = crate::media::background_command(std::env::current_exe().unwrap())
                .args(["--exact", "process_job::tests::helpers_stop_on_normal_and_forced_exit", "--include-ignored"])
                .env(FIXTURE, dir.path()).spawn().unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            let pid = loop {
                if let Some(pid) = fs::read_to_string(dir.path().join("helper")).ok().and_then(|pid| pid.parse().ok()) {
                    break pid;
                }
                assert!(app.try_wait().unwrap().is_none(), "Editor exited before spawning its helper");
                assert!(Instant::now() < deadline, "Editor did not spawn its helper");
                thread::sleep(Duration::from_millis(20));
            };
            let helper = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid).unwrap() };
            let _handle = unsafe { OwnedHandle::from_raw_handle(helper.0) };
            if force { app.kill().unwrap(); }
            else { fs::write(dir.path().join("exit"), "").unwrap(); }
            let status = app.wait().unwrap();
            assert_eq!(status.success(), !force);
            assert_eq!(unsafe { WaitForSingleObject(helper, 3000) }, WAIT_OBJECT_0,
                "Helper {pid} survived editor exit (forced={force})");
        }
    }
}
