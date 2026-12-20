//! Only sample the fields shown in the process table. No argument or environment reads.
use crate::Task;
use std::{collections::HashMap, mem};

#[derive(Default)]
pub struct Processes {
    pids: Vec<libc::pid_t>,
    previous: HashMap<u32, Sample>,
    last: u64,
}

struct Sample {
    started: (u64, u64),
    ticks: u64,
}

impl Sample {
    fn usage(&self, previous: Option<&Self>, elapsed: u64) -> Option<f32> {
        let previous = previous?;
        if self.started != previous.started || elapsed == 0 {
            return None;
        }
        let delta = self.ticks.checked_sub(previous.ticks)?;
        Some((100. * delta as f64 / elapsed as f64) as f32)
    }
}

impl Processes {
    fn list(&mut self) -> usize {
        loop {
            if self.pids.is_empty() {
                self.pids.resize(1024, 0);
            }
            let bytes = mem::size_of_val(self.pids.as_slice());
            // SAFETY: libproc takes the buffer size in bytes and returns a PID count.
            let n = unsafe { libc::proc_listallpids(self.pids.as_mut_ptr().cast(), bytes as i32) };
            if n <= 0 {
                return 0;
            }
            if (n as usize) < self.pids.len() {
                return n as usize;
            }
            self.pids.resize(self.pids.len() * 2, 0);
        }
    }

    pub fn refresh(&mut self, tasks: &mut Vec<Task>) {
        let count = self.list();
        // Use the same Mach clock as pti_total_user/system, including on Apple Silicon.
        #[allow(deprecated)]
        let now = unsafe { libc::mach_absolute_time() };
        let elapsed = now.saturating_sub(self.last);
        self.last = now;
        let mut samples = HashMap::with_capacity(count);
        tasks.clear();
        for &pid in &self.pids[..count] {
            if let Some(info) = task_info(pid) {
                let bsd = info.pbsd;
                let name = program_name(pid, &bsd);
                let sample = Sample {
                    started: (bsd.pbi_start_tvsec, bsd.pbi_start_tvusec),
                    ticks: info
                        .ptinfo
                        .pti_total_user
                        .saturating_add(info.ptinfo.pti_total_system),
                };
                tasks.push(Task {
                    pid: bsd.pbi_pid,
                    name,
                    cpu: sample.usage(self.previous.get(&bsd.pbi_pid), elapsed),
                    mem: info.ptinfo.pti_resident_size,
                });
                samples.insert(bsd.pbi_pid, sample);
            } else if let Some(name) = executable(pid) {
                // macOS can expose the executable but restrict its counters.
                tasks.push(Task {
                    pid: pid as u32,
                    name,
                    cpu: None,
                    mem: 0,
                });
            }
        }
        self.previous = samples;
    }
}

fn task_info(pid: libc::pid_t) -> Option<libc::proc_taskallinfo> {
    let mut info = mem::MaybeUninit::<libc::proc_taskallinfo>::zeroed();
    let bytes = size_of::<libc::proc_taskallinfo>() as i32;
    // SAFETY: Only read the matching C struct after a complete successful write.
    unsafe {
        let n = libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTASKALLINFO,
            0,
            info.as_mut_ptr().cast(),
            bytes,
        );
        (n == bytes).then(|| info.assume_init())
    }
}

fn program_name(pid: libc::pid_t, bsd: &libc::proc_bsdinfo) -> String {
    let name = bsd.pbi_name.map(|c| c as u8);
    let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    // The registered name may be absent or truncated. Prefer the full basename.
    if (end == 0 || end >= name.len() - 1)
        && let Some(full) = executable(pid)
    {
        return full;
    }
    if end > 0 {
        return clean(&name[..end]);
    }
    let comm = bsd.pbi_comm.map(|c| c as u8);
    clean(comm.split(|&c| c == 0).next().unwrap_or_default())
}

fn executable(pid: libc::pid_t) -> Option<String> {
    let mut path = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: The output buffer has the full documented capacity.
    let len = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
    let path = path.get(..usize::try_from(len).ok()?)?;
    let name = path.rsplit(|&b| b == b'/').next()?;
    (!name.is_empty()).then(|| clean(name))
}

fn clean(bytes: &[u8]) -> String {
    let mut name = String::from_utf8_lossy(bytes).into_owned();
    name.retain(|c| !c.is_control());
    if name.trim().is_empty() {
        return "—".into();
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_names_are_safe_to_display() {
        assert_eq!(clean(b"\n\x1b\t"), "—");
        assert_eq!(clean(b"\rtest\nprocess\0"), "testprocess");
    }

    #[test]
    fn cpu_delta_distinguishes_idle_new_and_reused_pids() {
        let mut sample = Sample {
            started: (100, 12),
            ticks: 240,
        };
        assert_eq!(sample.usage(None, 100), None);
        assert_eq!(sample.usage(Some(&sample), 100), Some(0.));
        let prior = Sample {
            started: sample.started,
            ticks: 80,
        };
        assert_eq!(sample.usage(Some(&prior), 100), Some(160.));
        assert_eq!(sample.usage(Some(&prior), 0), None);
        assert_eq!(prior.usage(Some(&sample), 100), None);
        sample.started.1 += 1;
        assert_eq!(sample.usage(Some(&prior), 100), None);
    }
}
