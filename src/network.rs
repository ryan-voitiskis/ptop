//! Read 64-bit byte counters in bulk without enumerating addresses or querying each interface.
use libc::ifmibdata;
use std::{mem, ptr};

pub struct Network {
    previous: Vec<ifmibdata>,
    current: Vec<ifmibdata>,
}

impl Network {
    pub fn new() -> Self {
        let mut previous = Vec::new();
        read_counters(&mut previous);
        Self {
            previous,
            current: Vec::new(),
        }
    }

    pub fn sample(&mut self, seconds: f64) -> (Option<u64>, Option<u64>) {
        read_counters(&mut self.current);
        let delta = difference(&self.previous, &self.current);
        mem::swap(&mut self.current, &mut self.previous);
        match delta {
            Some((rx, tx)) => (
                Some((rx as f64 / seconds) as u64),
                Some((tx as f64 / seconds) as u64),
            ),
            None => (None, None),
        }
    }
}

fn difference(previous: &[ifmibdata], current: &[ifmibdata]) -> Option<(u64, u64)> {
    let mut result = None;
    for new in current {
        let Some(old) = previous.iter().find(|p| p.ifmd_name == new.ifmd_name) else {
            continue;
        };
        let (rx, tx) = result.get_or_insert((0, 0));
        *rx += new
            .ifmd_data
            .ifi_ibytes
            .saturating_sub(old.ifmd_data.ifi_ibytes);
        *tx += new
            .ifmd_data
            .ifi_obytes
            .saturating_sub(old.ifmd_data.ifi_obytes);
    }
    result
}

fn read_counters(out: &mut Vec<ifmibdata>) {
    use libc::{CTL_NET, IFDATA_GENERAL, IFMIB_IFALLDATA, NETLINK_GENERIC, PF_LINK};
    let mut mib = [
        CTL_NET,
        PF_LINK,
        NETLINK_GENERIC,
        IFMIB_IFALLDATA,
        0,
        IFDATA_GENERAL,
    ];
    let mut bytes = 0;
    out.clear();
    // SAFETY: Query the required byte size, then supply that much initialized storage.
    // ifmibdata contains only integer fields. A hot-plug race can fail the second call.
    unsafe {
        let n = mib.len() as u32;
        if libc::sysctl(
            mib.as_mut_ptr(),
            n,
            ptr::null_mut(),
            &mut bytes,
            ptr::null_mut(),
            0,
        ) != 0
            || bytes == 0
        {
            return;
        }
        out.resize(bytes.div_ceil(size_of::<ifmibdata>()), mem::zeroed());
        if libc::sysctl(
            mib.as_mut_ptr(),
            n,
            out.as_mut_ptr().cast(),
            &mut bytes,
            ptr::null_mut(),
            0,
        ) != 0
        {
            out.clear();
            return;
        }
    }
    out.truncate(bytes / size_of::<ifmibdata>());
    out.retain(|i| i.ifmd_name.starts_with(&[b'e' as i8, b'n' as i8]));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hot_plug_and_counter_resets_do_not_create_spikes() {
        let adapter = |id: i8, rx, tx| {
            // SAFETY: Same all-integer layout as the sysctl buffer.
            let mut data: ifmibdata = unsafe { mem::zeroed() };
            data.ifmd_name[2] = id;
            data.ifmd_data.ifi_ibytes = rx;
            data.ifmd_data.ifi_obytes = tx;
            data
        };
        let previous = [
            adapter(0, 1 << 34, 500),
            adapter(1, 20, 5),
            adapter(2, 100, 100),
        ];
        let current = [
            adapter(3, 20_000, 20_000),
            adapter(1, 40, 25),
            adapter(0, (1 << 34) + 50, 0),
        ];
        assert_eq!(difference(&previous, &current), Some((70, 20)));
        assert_eq!(difference(&[], &current), None);
        assert_eq!(difference(&current, &current), Some((0, 0)));
    }
}
