//! Only sample the fields shown in the process table. No argument or environment reads.
use crate::Task;
use std::{collections::HashMap, mem};

#[derive(Default)]
pub struct Processes {
    pids: Vec<libc::pid_t>,
    previous: HashMap<u32, Previous>,
    last: u64,
}

#[derive(Default)]
struct Previous {
    sample: Option<Sample>,
    image: Option<(u64, i32)>,
    name: String,
    updated: u64,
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
        // The UI sorts rows. Reclaim each reusable string by PID before refilling.
        for task in tasks.drain(..) {
            if let Some(prev) = self.previous.get_mut(&task.pid) {
                prev.name = task.name;
            }
        }
        tasks.reserve(count);
        self.previous
            .reserve(count.saturating_sub(self.previous.len()));
        for &pid in &self.pids[..count] {
            let prev = self.previous.entry(pid as u32).or_default();
            let (cpu, mem) = if let Some(info) = task_info(pid) {
                let bsd = info.pbsd;
                prev.program_name(pid, &bsd);
                let sample = Sample {
                    started: (bsd.pbi_start_tvsec, bsd.pbi_start_tvusec),
                    ticks: info
                        .ptinfo
                        .pti_total_user
                        .saturating_add(info.ptinfo.pti_total_system),
                };
                let cpu = sample.usage(prev.sample.as_ref(), elapsed);
                prev.sample = Some(sample);
                (cpu, info.ptinfo.pti_resident_size)
            } else {
                // macOS can expose the executable but restrict its counters.
                if !prev.executable(pid) {
                    continue;
                }
                prev.sample = None;
                (None, 0)
            };
            prev.updated = now;
            tasks.push(Task {
                pid: pid as u32,
                name: mem::take(&mut prev.name),
                cpu,
                mem,
            });
        }
        self.previous.retain(|_, prev| prev.updated == now);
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

// XNU proc_info_private.h: a process's unique ID distinguishes PID reuse,
// and the version changes on exec even when its PID and start time don't.
fn image_id(pid: libc::pid_t) -> Option<(u64, i32)> {
    const PROC_PIDUNIQIDENTIFIERINFO: i32 = 17;
    #[repr(C)]
    #[derive(Default)]
    struct Identity {
        uuid: [u8; 16],
        unique_id: u64,
        parent: u64,
        version: i32,
        parent_version: i32,
        reserved: [u64; 2],
    }
    let mut info = Identity::default();
    let bytes = size_of::<Identity>() as i32;
    // SAFETY: The kernel writes at most bytes, and only a full result is used.
    let len = unsafe {
        libc::proc_pidinfo(
            pid,
            PROC_PIDUNIQIDENTIFIERINFO,
            0,
            (&raw mut info).cast(),
            bytes,
        )
    };
    (len == bytes && info.unique_id != 0).then_some((info.unique_id, info.version))
}

impl Previous {
    fn program_name(&mut self, pid: libc::pid_t, bsd: &libc::proc_bsdinfo) {
        let name = bsd.pbi_name.map(|c| c as u8);
        let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        if (end == 0 || end >= name.len() - 1) && self.executable(pid) {
            return;
        }
        self.image = None;
        if end > 0 {
            clean(&mut self.name, &name[..end]);
        } else {
            let comm = bsd.pbi_comm.map(|c| c as u8);
            clean(
                &mut self.name,
                comm.split(|&c| c == 0).next().unwrap_or_default(),
            );
        }
    }

    fn can_reuse_path(&self, id: Option<(u64, i32)>) -> bool {
        id.is_some() && id == self.image && !self.name.is_empty()
    }

    fn executable(&mut self, pid: libc::pid_t) -> bool {
        // Look up only truncated and restricted names. If the identity query
        // is unavailable, read the basename on every scan as usual.
        let id = image_id(pid);
        if self.can_reuse_path(id) {
            return true;
        }
        let mut path = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        // SAFETY: The output buffer has the full documented capacity.
        let len = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
        let Some(name) = path
            .get(..len as usize)
            .and_then(|p| p.rsplit(|&b| b == b'/').next())
            .filter(|n| !n.is_empty())
        else {
            return false;
        };
        self.image = id;
        clean(&mut self.name, name);
        true
    }
}

fn clean(name: &mut String, bytes: &[u8]) {
    name.clear();
    name.push_str(&String::from_utf8_lossy(bytes));
    name.retain(|c| !c.is_control());
    if name.trim().is_empty() {
        name.clear();
        name.push('—');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_names_are_safe_to_display() {
        let mut name = String::from("prior");
        clean(&mut name, b"\n\x1b\t");
        assert_eq!(name, "—");
        clean(&mut name, b"\rtest\nprocess\0");
        assert_eq!(name, "testprocess");
    }

    #[test]
    fn path_cache_requires_the_same_process_and_executable() {
        let mut previous = Previous {
            image: Some((17, 3)),
            name: "program".into(),
            ..Previous::default()
        };
        assert!(previous.can_reuse_path(Some((17, 3))));
        assert!(!previous.can_reuse_path(Some((19, 3)))); // PID reused
        assert!(!previous.can_reuse_path(Some((17, 4)))); // exec
        assert!(!previous.can_reuse_path(None));
        previous.image = None;
        assert!(!previous.can_reuse_path(None));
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
