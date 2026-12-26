//! Read the AppleSMC fan count, maximum speeds and actual tachometers.
use super::{IOObjectRelease, IOServiceGetMatchingService, IOServiceMatching};
use crate::FanSpeed;

unsafe extern "C" {
    static mach_task_self_: u32;
    fn IOServiceOpen(service: u32, task: u32, kind: u32, port: *mut u32) -> i32;
    fn IOServiceClose(port: u32) -> i32;
    fn IOConnectCallStructMethod(
        port: u32,
        selector: u32,
        request: *const Message,
        len: usize,
        reply: *mut Message,
        size: *mut usize,
    ) -> i32;
}

// AppleSMC selector 2. Keep unused fields and padding explicitly zeroed.
#[repr(C)]
#[derive(Default)]
struct Message {
    key: u32,
    reserved: [u32; 6],
    len: u32,
    kind: u32,
    attributes: u32,
    result: u8,
    status: u8,
    command: u8,
    padding: [u8; 5],
    data: [u8; 32],
}
const _: () = assert!(size_of::<Message>() == 80);

pub(super) struct Fans {
    port: u32,
    probes: Vec<Probe>,
}

struct Probe {
    key: [u8; 4],
    max_rpm: Option<u32>,
}

fn tachometer(i: u8) -> [u8; 4] {
    [b'F', b'0' + i, b'A', b'c']
}

fn rpm(bytes: [u8; 4]) -> Option<u32> {
    let speed = f32::from_le_bytes(bytes);
    (0.0..=20_000.0)
        .contains(&speed)
        .then(|| speed.round() as u32)
}

fn fastest(probes: &[Probe], read: impl Fn([u8; 4]) -> Option<u32>) -> Option<FanSpeed> {
    probes
        .iter()
        .filter_map(|p| Some((read(p.key)?, p.max_rpm)))
        .max_by_key(|(rpm, max)| (*rpm, max.is_some()))
        .map(|(rpm, max)| FanSpeed::new(rpm, max))
}

impl Fans {
    pub(super) fn new() -> Option<Self> {
        let mut port = 0;
        // SAFETY: Matching consumes the query. Release the service even if opening fails.
        unsafe {
            let query = IOServiceMatching(c"AppleSMC".as_ptr());
            if query.is_null() {
                return None;
            }
            let service = IOServiceGetMatchingService(0, query);
            if service == 0 {
                return None;
            }
            let status = IOServiceOpen(service, mach_task_self_, 0, &mut port);
            IOObjectRelease(service);
            if status != 0 || port == 0 {
                return None;
            }
        }
        let mut fans = Self {
            port,
            probes: Vec::new(),
        };
        // Cache each fan's hardware maximum once. Only actual RPM needs polling.
        fans.check(*b"FNum", *b"ui8 ", 1)?;
        let count = fans.read(*b"FNum", 1)?.data[0];
        if !(1..=10).contains(&count) {
            return None;
        }
        for i in 0..count {
            let key = tachometer(i);
            if fans.check(key, *b"flt ", 4).is_none() {
                continue;
            }
            let limit = [b'F', b'0' + i, b'M', b'x'];
            let max_rpm = fans
                .check(limit, *b"flt ", 4)
                .and_then(|_| fans.read_rpm(limit))
                .filter(|&rpm| rpm > 0);
            fans.probes.push(Probe { key, max_rpm });
        }
        (!fans.probes.is_empty()).then_some(fans)
    }

    fn check(&self, key: [u8; 4], kind: [u8; 4], len: u32) -> Option<()> {
        let info = self.read(key, 0)?;
        (info.len == len && info.kind.to_be_bytes() == kind).then_some(())
    }

    fn read(&self, key: [u8; 4], len: u32) -> Option<Message> {
        let request = Message {
            key: u32::from_be_bytes(key),
            command: if len == 0 { 9 } else { 5 }, // key info or read bytes
            len,
            ..Message::default()
        };
        let mut reply = Message::default();
        let mut size = size_of::<Message>();
        // SAFETY: Both buffers live across the synchronous call on our open port.
        let status = unsafe {
            IOConnectCallStructMethod(self.port, 2, &request, size, &mut reply, &mut size)
        };
        (status == 0 && size == size_of::<Message>() && reply.result == 0 && reply.status == 0)
            .then_some(reply)
    }

    fn read_rpm(&self, key: [u8; 4]) -> Option<u32> {
        let reply = self.read(key, 4)?;
        rpm(reply.data[..4].try_into().ok()?)
    }

    pub(super) fn sample(&self) -> Option<FanSpeed> {
        fastest(&self.probes, |key| self.read_rpm(key))
    }
}

impl Drop for Fans {
    fn drop(&mut self) {
        // SAFETY: Only successfully opened connections are stored.
        unsafe {
            IOServiceClose(self.port);
        }
    }
}

#[test]
fn fastest_fan_keeps_its_own_limit_even_when_another_fan_is_missing() {
    let mut probes = [
        Probe {
            key: *b"F0Ac",
            max_rpm: Some(3000),
        },
        Probe {
            key: *b"F2Ac",
            max_rpm: Some(5000),
        },
    ];
    let sample = |a, b| fastest(&probes, |key| if key == *b"F0Ac" { a } else { b });
    let fan = sample(Some(2700), Some(3000)).unwrap();
    assert_eq!((fan.rpm, fan.percent), (3000, Some(60)));
    assert_eq!(sample(None, Some(2500)).unwrap().percent, Some(50));
    assert_eq!(sample(Some(1500), None).unwrap().percent, Some(50));
    assert!(sample(None, None).is_none());
    probes[1].max_rpm = None;
    let fan = fastest(&probes, |key| {
        if key == *b"F0Ac" {
            Some(2000)
        } else {
            Some(3000)
        }
    })
    .unwrap();
    assert_eq!((fan.rpm, fan.percent), (3000, None));
}

#[test]
fn tachometers_preserve_stopped_fans_and_reject_invalid_speeds() {
    assert_eq!(tachometer(1), *b"F1Ac");
    assert_eq!(rpm([0; 4]), Some(0));
    assert_eq!(rpm([0, 0xa0, 0x9a, 0x44]), Some(1237));
    for value in [-1., f32::NAN, f32::INFINITY, 65_535.] {
        assert_eq!(rpm(value.to_le_bytes()), None);
    }
}
