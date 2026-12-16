use super::*;

pub(super) fn measured<T>(run: impl FnOnce() -> T) -> (T, RuntimeCounters) {
    struct Interval;

    impl Drop for Interval {
        fn drop(&mut self) {
            wizc::memory::stop_runtime_counters();
        }
    }

    wizc::memory::reset_runtime_counters();
    let _interval = Interval;
    (run(), wizc::memory::runtime_counters())
}

#[derive(Default)]
pub(super) struct GuestPeaks {
    bytes: Mutex<BTreeMap<&'static str, BTreeMap<String, u64>>>,
}

impl GuestPeaks {
    pub(super) fn record(&self, engine: &'static str, program: &str, counters: &RuntimeCounters) {
        let mut bytes = self.bytes.lock().unwrap();
        let peak = bytes
            .entry(engine)
            .or_default()
            .entry(program.to_owned())
            .or_default();
        *peak = (*peak).max(counters.peak_guest_bytes);
    }

    pub(super) fn report(self) {
        let limit = ExecutionProfile::default().max_memory();
        for (engine, programs) in self.bytes.into_inner().unwrap() {
            for (label, bytes) in &programs {
                eprintln!("guest peak {engine} {bytes} bytes {label}");
            }
            if let Some((label, bytes)) = programs.iter().max_by_key(|(_, bytes)| **bytes) {
                eprintln!(
                    "largest guest peak {engine} {bytes} of {limit} bytes {label} ({} programs)",
                    programs.len()
                );
            }
        }
    }
}
