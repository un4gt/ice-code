//! Process counters for the opt-in desktop sampler. No child processes or GPU allocations.
use iced_futures::futures::{SinkExt, Stream};
use std::time::{Duration, SystemTime};

#[derive(Debug, Clone, Copy)]
pub struct Sample {
    pub reason: &'static str,
    pub captured: SystemTime,
    pub resident_bytes: Option<usize>,
    pub peak_resident_bytes: Option<usize>,
    pub read_bytes: Option<u64>,
    pub private_resident_bytes: Option<usize>,
    pub private_commit_bytes: Option<usize>,
    pub handles: Option<u32>,
}

impl Sample {
    fn new(reason: &'static str) -> Self {
        Self {
            reason,
            captured: SystemTime::now(),
            resident_bytes: None,
            peak_resident_bytes: None,
            read_bytes: None,
            private_resident_bytes: None,
            private_commit_bytes: None,
            handles: None,
        }
    }
}

/// The subscription owns both the timer and the power listener. Dropping it stops sampling.
pub fn samples() -> impl Stream<Item = Sample> {
    iced_futures::stream::channel(1, async |mut output| {
        let mut timer = tokio::time::interval(Duration::from_secs(60));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        #[cfg(windows)]
        let mut power = POWER.subscribe();
        let mut reason = "start";
        loop {
            #[cfg(windows)]
            let sample = tokio::select! {
                biased;
                event = power.recv() => match event {
                    Ok(sample) => sample,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                },
                _ = timer.tick() => read(reason),
            };
            #[cfg(target_os = "linux")]
            let sample = {
                timer.tick().await;
                // Reading smaps_rollup can walk many page tables. Keep it off the UI thread.
                let Ok(sample) = tokio::task::spawn_blocking(move || read(reason)).await else {
                    continue;
                };
                sample
            };
            reason = "interval";
            if output.send(sample).await.is_err() {
                break;
            }
        }
    })
}

#[cfg(windows)]
static POWER: std::sync::LazyLock<tokio::sync::broadcast::Sender<Sample>> =
    std::sync::LazyLock::new(|| tokio::sync::broadcast::channel(8).0);

#[cfg(windows)]
pub(crate) fn power_event(reason: &'static str) {
    // Windows can freeze us before iced next polls the stream. Capture at notification time.
    if POWER.receiver_count() != 0 {
        let _ = POWER.send(read(reason));
    }
}

#[cfg(windows)]
fn read(reason: &'static str) -> Sample {
    use windows::Win32::System::{
        ProcessStatus::{
            GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX, PROCESS_MEMORY_COUNTERS_EX2,
        },
        Threading::{GetCurrentProcess, GetProcessHandleCount, GetProcessIoCounters, IO_COUNTERS},
    };

    let mut sample = Sample::new(reason);
    let mut counters = PROCESS_MEMORY_COUNTERS_EX2 {
        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32,
        ..Default::default()
    };
    let mut count = 0;
    let mut io = IO_COUNTERS::default();
    // SAFETY: the current-process pseudo-handle needs no close. Both extended
    // structures have the required prefix and we pass the exact buffer size.
    unsafe {
        let process = GetCurrentProcess();
        if GetProcessIoCounters(process, &mut io).is_ok() {
            sample.read_bytes = Some(io.ReadTransferCount);
        }
        if GetProcessHandleCount(process, &mut count).is_ok() {
            sample.handles = Some(count);
        }
        if GetProcessMemoryInfo(process, (&raw mut counters).cast(), counters.cb).is_ok() {
            sample.resident_bytes = Some(counters.WorkingSetSize);
            sample.peak_resident_bytes = Some(counters.PeakWorkingSetSize);
            sample.private_commit_bytes = Some(counters.PrivateUsage);
            if counters.cb as usize == size_of::<PROCESS_MEMORY_COUNTERS_EX2>() {
                sample.private_resident_bytes = Some(counters.PrivateWorkingSetSize);
            }
        } else {
            let mut legacy = PROCESS_MEMORY_COUNTERS_EX {
                cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
                ..Default::default()
            };
            if GetProcessMemoryInfo(process, (&raw mut legacy).cast(), legacy.cb).is_ok() {
                sample.resident_bytes = Some(legacy.WorkingSetSize);
                sample.peak_resident_bytes = Some(legacy.PeakWorkingSetSize);
                sample.private_commit_bytes = Some(legacy.PrivateUsage);
            }
        }
    }
    sample
}

#[cfg(target_os = "linux")]
fn read(reason: &'static str) -> Sample {
    fn bytes(text: &str, key: &str) -> Option<usize> {
        let value = text.lines().find_map(|line| line.strip_prefix(key))?;
        value
            .split_whitespace()
            .next()?
            .parse::<usize>()
            .ok()?
            .checked_mul(1024)
    }
    let mut sample = Sample::new(reason);
    if let Ok(rollup) = std::fs::read_to_string("/proc/self/smaps_rollup") {
        sample.resident_bytes = bytes(&rollup, "Rss:");
        sample.private_resident_bytes = bytes(&rollup, "Private_Clean:")
            .zip(bytes(&rollup, "Private_Dirty:"))
            .and_then(|(clean, dirty)| clean.checked_add(dirty));
    }
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        sample.peak_resident_bytes = bytes(&status, "VmHWM:");
        sample.resident_bytes = sample.resident_bytes.or_else(|| bytes(&status, "VmRSS:"));
    }
    if let Ok(io) = std::fs::read_to_string("/proc/self/io") {
        sample.read_bytes = io
            .lines()
            .find_map(|line| line.strip_prefix("rchar:"))
            .and_then(|value| value.trim().parse().ok());
    }
    sample
}
