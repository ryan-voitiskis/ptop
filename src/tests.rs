use super::*;
use ratatui::{buffer::Buffer, layout::Rect};

pub fn fixture(pressure: usize) -> Data {
    let hot = [78, 89, 96, 103, 0][pressure];
    let mut d = Data {
        model: "Apple M5".into(),
        thermal: Thermal {
            pressure,
            hot: (hot > 0).then_some(hot),
            mean: (hot > 0).then_some(hot.saturating_sub(8)),
            battery: Some(35),
            fan: Some(FanSpeed::new(2450, Some(4900))),
        },
        gpu_mhz: Some(1350),
        used: 17_300_000_000,
        total: 24 << 30,
        swap: 2_300_000_000,
        cores: vec![83, 92, 58, 53, 74, 88, 24, 45, 15, 9],
        ..Data::default()
    };
    let mut seed = 18u32;
    for i in 0..240 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let x = i as f64;
        let noise = ((seed >> 24) as f64 / 255.0) - 0.5;
        let cpu =
            (48. + (x * 0.16).sin() * 24. + (x * 0.34).cos() * 11. + noise * 28.).clamp(0., 100.);
        d.record(Point {
            cpu: cpu as u8,
            gpu: Some((43. + (x * 0.105).cos() * 31. + noise * 20.) as u8),
            hot: Some((hot as f64 - 7. + (x * 0.09).sin() * 9. + noise * 5.) as u8),
            mem: (58. + x / 26. + noise * 2.) as u8,
            down: Some((1_750_000. * (1.1 + (x * 0.23).cos() + noise)) as u64),
            up: Some((150_000. * (1.2 + (x * 0.39).sin() + noise)) as u64),
        });
    }
    let point = d.history.back_mut().unwrap();
    point.hot = d.thermal.hot;
    point.cpu = 54;
    point.mem = 67;
    let programs = [
        "rustc",
        "WindowServer",
        "Ghostty",
        "node",
        "Firefox",
        "mds_stores",
        "swift-frontend",
        "Code Helper",
        "coreaudiod",
        "kernel_task",
        "cargo",
        "Finder",
        "fileproviderd",
        "Safari",
        "Dock",
        "bird",
        "launchd",
        "sysmond",
        "bluetoothd",
        "notifyd",
        "powerd",
        "zsh",
        "Spotlight",
        "loginwindow",
        "Terminal",
        "screencapture",
        "logd",
        "trustd",
        "iconservicesd",
        "cloudphotosd",
        "sharingd",
        "airportd",
    ];
    for (i, name) in programs.iter().enumerate() {
        d.procs.push(Task {
            pid: 103 + (i as u32 * 7511) % 61000,
            name: name.to_string(),
            cpu: Some(230. / (1. + i as f32 * 1.8)),
            mem: ((173 + i * 311) % 923 + 8) as u64 * 1048576,
        });
    }
    d
}
fn lines(b: &Buffer) -> Vec<String> {
    b.content
        .chunks(b.area.width as usize)
        .map(|row| row.iter().map(|c| c.symbol()).collect())
        .collect()
}

#[test]
fn visible_history_tracks_half_cells_past_capacity_and_after_restart() {
    let mut d = fixture(0);
    for cpu in [100, 4, 5, 6, 7] {
        d.record(Point {
            cpu,
            ..Point::default()
        });
    }
    assert_eq!(d.history.len(), 240);
    assert_eq!(d.visible(2).map(|p| p.cpu).collect::<Vec<_>>(), [7, 6, 5]);
    assert_eq!(d.visible(0).count(), 0);
    d.record(Point::default());
    assert_eq!(
        d.visible(2).map(|p| p.cpu).collect::<Vec<_>>(),
        [0, 7, 6, 5]
    );
    d.history.clear();
    d.record(Point::default());
    assert!(d.half_cell);
    assert_eq!(d.visible(1).count(), 1);
}

#[test]
fn wide_history_survives_shrinking_and_keeps_heatmap_in_phase() {
    let mut d = Data {
        cores: vec![10, 20],
        ..Data::default()
    };
    d.keep_width(273);
    for i in 0..560 {
        if i == 300 {
            d.keep_width(76);
        }
        d.cores[0] = if i % 2 == 0 { 10 } else { 80 };
        d.record(Point::default());
    }
    d.keep_width(273);
    assert_eq!(d.visible(273).count(), 546);
    assert_eq!(d.history.len(), 546);
    assert_eq!(d.core_history[0].len(), 273);
    assert!(d.core_history[0].iter().all(|&v| v == 45));
    assert!(d.core_history[1].iter().all(|&v| v == 20));
    d.record(Point::default());
    assert_eq!(d.visible(273).count(), 545);
    assert_eq!(d.core_history[0].len(), 273);
    assert_eq!(d.core_history[0].back(), Some(&80));
    d.history.clear();
    d.record(Point::default());
    assert_eq!(d.core_history[0].len(), 1);
    assert!(d.half_cell);
}

#[test]
fn mirror_ticks_follow_the_recorded_interval_while_paused() {
    let mut d = fixture(0);
    let mut v = View {
        paused: true,
        ..View::default()
    };
    let ticks = |d: &Data, v: &View| {
        let mut b = Buffer::empty(Rect::new(0, 0, 273, 72));
        ui::render(&mut b, d, v);
        let rows = lines(&b);
        let axis = rows.iter().find(|s| s.contains('┼')).unwrap();
        axis.chars()
            .rev()
            .skip(2)
            .enumerate()
            .filter_map(|(age, c)| (c == '┼').then_some(age))
            .collect::<Vec<_>>()
    };
    let normal = ticks(&d, &v);
    assert_eq!(normal, (0..269).step_by(30).collect::<Vec<_>>());
    v.eco = true;
    assert_eq!(ticks(&d, &v), normal);
    d.history_eco = true;
    assert_eq!(ticks(&d, &v), (0..269).step_by(15).collect::<Vec<_>>());
}

#[test]
fn graphs_cycle_independently_of_the_theme_and_filter() {
    let mut d = fixture(0);
    let mut v = View::default();
    let send = |v: &mut View, d: &mut Data, ch| {
        assert!(!v.key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE), d, 8));
    };
    assert_eq!(v.graph, Graph::Mirror);
    send(&mut v, &mut d, ' ');
    for graph in [Graph::Crest, Graph::Heatmap, Graph::Mirror] {
        send(&mut v, &mut d, 'g');
        assert_eq!(v.design, 0);
        assert_eq!(v.graph, graph);
        let mut b = Buffer::empty(Rect::new(0, 0, 76, 22));
        ui::render(&mut b, &d, &v);
        let rows = lines(&b);
        assert!(rows[0].contains(graph.name()));
        assert!(rows[21].contains("g graph") && rows[21].contains("PAUSED"));
    }
    for ch in "t/g".chars() {
        send(&mut v, &mut d, ch);
    }
    assert_eq!(v.filter, "g");
    assert_eq!(v.design, 1);
    assert_eq!(v.graph, Graph::Mirror);
}

#[test]
fn geometry_and_warnings() {
    for (w, h) in [
        (76, 22),
        (80, 24),
        (100, 30),
        (112, 36),
        (137, 52),
        (162, 60),
    ] {
        for design in 0..3 {
            for (state, word) in ["NOMINAL", "FAIR", "SERIOUS", "CRITICAL", "UNKNOWN"]
                .iter()
                .enumerate()
            {
                for hide_tasks in [false, true] {
                    let mut b = Buffer::empty(Rect::new(0, 0, w, h));
                    ui::render(
                        &mut b,
                        &fixture(state),
                        &View {
                            design,
                            hide_tasks,
                            ..View::default()
                        },
                    );
                    let rows = lines(&b);
                    let pos = |key: &str| rows.iter().position(|l| l.contains(key));
                    assert!(pos("temps") < pos(" mem "));
                    assert_eq!(pos(" mem "), pos(" net "));
                    assert_eq!(pos("proc ").is_none(), hide_tasks);
                    assert!(!rows.join("").contains("disks"));
                    assert!(pos(&format!("● {word}")).is_some());
                }
            }
        }
    }
}

#[test]
fn high_hotspot_is_independent_of_macos_pressure() {
    let mut d = fixture(0);
    d.thermal.hot = Some(100);
    d.history.back_mut().unwrap().hot = d.thermal.hot;
    for (pressure, label) in [(0, "NOMINAL"), (3, "CRITICAL")] {
        d.thermal.pressure = pressure;
        let text = ui::snapshot(&d);
        assert!(text.contains("Hotspot 100°C VERY HOT"));
        assert!(text.contains(&format!("macOS thermal pressure {label}")));
        assert!(!text.contains("throttl"));
        for design in 0..3 {
            let view = View {
                design,
                ..View::default()
            };
            for (w, h) in [(26, 8), (32, 8), (36, 16), (76, 22), (137, 52)] {
                let mut b = Buffer::empty(Rect::new(0, 0, w, h));
                ui::render(&mut b, &d, &view);
                let rows = lines(&b);
                let cells = |needle: &str| {
                    rows.iter()
                        .zip(b.content.chunks(w as usize))
                        .find_map(|(line, cells)| {
                            let (before, _) = line.split_once(needle)?;
                            let start = before.chars().count();
                            Some(&cells[start..start + needle.chars().count()])
                        })
                        .unwrap_or_else(|| panic!("Missing {needle} at {w}×{h}, design {design}"))
                };
                let hot = if w == 137 && design != 2 {
                    "▄█  █▀█ █▀█ °C"
                } else {
                    "100°C"
                };
                let red = ratatui::style::Color::Rgb(255, 98, 105);
                for key in [hot, "VERY HOT"] {
                    assert!(cells(key).iter().all(|c| c.symbol() == " " || c.fg == red));
                }
                let state_colour = if pressure == 0 {
                    ratatui::style::Color::Rgb(80, 250, 123)
                } else {
                    red
                };
                assert!(
                    cells(&format!("● {label}"))
                        .iter()
                        .all(|c| c.fg == state_colour)
                );
                assert!(rows.iter().any(|r| r.contains("Fan 2450 RPM (50%)")));
                assert!(rows.iter().any(|r| r.to_lowercase().contains("pressure")));
            }
        }
    }
}

#[test]
fn temperature_bands_never_change_the_pressure_report() {
    let mut d = fixture(0);
    for (hot, label) in [
        (69, "COOL"),
        (70, "WARM"),
        (89, "WARM"),
        (90, "HOT"),
        (96, "HOT"),
        (99, "HOT"),
        (100, "VERY HOT"),
    ] {
        d.thermal.hot = Some(hot);
        let text = ui::snapshot(&d);
        assert!(text.contains(&format!("Hotspot {hot}°C {label}  ")));
        assert!(text.contains("macOS thermal pressure NOMINAL"));
    }
}

#[test]
fn fan_percent_uses_the_hardware_maximum() {
    for (rpm, max_rpm, expected) in [
        (2615, Some(4900), Some(53)),
        (2500, Some(6550), Some(38)),
        (4895, Some(4900), Some(100)),
        (4950, Some(4900), Some(100)),
        (0, Some(4900), Some(0)),
        (2450, Some(0), None),
        (2450, None, None),
    ] {
        assert_eq!(FanSpeed::new(rpm, max_rpm).percent, expected);
    }
}

#[test]
fn fan_percentage_is_optional_and_never_partially_drawn() {
    let mut d = fixture(0);
    for (width, max_rpm, expected) in [
        (17, Some(4900), "Fan 2450 RPM"),
        (18, Some(4900), "Fan 2450 RPM (50%)"),
        (30, None, "Fan 2450 RPM"),
        (30, Some(0), "Fan 2450 RPM"),
    ] {
        d.thermal.fan = Some(FanSpeed::new(2450, max_rpm));
        let mut b = Buffer::empty(Rect::new(0, 0, width, 8));
        ui::render(&mut b, &d, &View::default());
        assert_eq!(lines(&b)[2].trim(), expected);
        let snapshot = if max_rpm == Some(4900) {
            "Fan 2450 RPM (50%)"
        } else {
            "Fan 2450 RPM"
        };
        assert!(ui::snapshot(&d).contains(&format!("  {snapshot}  Battery")));
    }
}

#[test]
fn clocks_and_fans_need_valid_samples() {
    let mut d = fixture(0);
    d.thermal.fan = Some(FanSpeed::new(0, Some(4900)));
    for design in 0..3 {
        let view = View {
            design,
            ..View::default()
        };
        let mut b = Buffer::empty(Rect::new(0, 0, 137, 52));
        ui::render(&mut b, &d, &view);
        let text = lines(&b).join(" ");
        for key in ["1350 MHz", "Fan 0 RPM (0%)"] {
            assert!(text.contains(key), "{key} missing in {design}");
            assert!(ui::snapshot(&d).contains(key));
        }
    }
    d.gpu_mhz = None;
    d.thermal.fan = None;
    let mut b = Buffer::empty(Rect::new(0, 0, 137, 52));
    ui::render(&mut b, &d, &View::default());
    for text in [lines(&b).join(" "), ui::snapshot(&d)] {
        assert!(!text.contains("RPM") && !text.contains("MHz"));
    }
}

#[test]
fn narrow_and_wide_panels_keep_all_temperature_labels() {
    let mut d = fixture(3);
    d.thermal.fan = Some(FanSpeed::new(12_345, Some(12_345)));
    for design in 0..3 {
        let view = View {
            design,
            ..View::default()
        };
        for width in [
            25, 26, 30, 31, 35, 36, 42, 48, 49, 50, 51, 52, 53, 54, 75, 76, 80, 98, 102, 103, 104,
            105, 110, 112, 117, 118, 137,
        ] {
            let mut b = Buffer::empty(Rect::new(0, 0, width, 36));
            ui::render(&mut b, &d, &view);
            let text = lines(&b).join(" ");
            for key in ["VERY HOT", "● CRITICAL", "Fan 12345 RPM (100%)"] {
                assert!(text.contains(key), "{key} at {width} in {design}");
            }
            if (36..76).contains(&width) {
                let (title, min_width) = if design == 2 {
                    ("hotspot history", 53)
                } else {
                    ("chip hotspot", 50)
                };
                assert_eq!(
                    text.contains(title),
                    width >= min_width,
                    "{width} in {design}"
                );
            }
        }
    }
}

#[test]
fn layout_boundaries_fit_with_help_and_processes_toggled() {
    let mut d = fixture(3);
    d.thermal.fan = Some(FanSpeed::new(20_000, Some(20_000)));
    for width in [
        0, 1, 15, 16, 25, 26, 30, 31, 35, 36, 49, 50, 52, 53, 75, 76, 112, 118,
    ] {
        for height in [0, 1, 8, 15, 16, 18, 19, 21, 22, 36] {
            let area = Rect::new(0, 0, width, height);
            let mut b = Buffer::empty(area);
            for design in 0..3 {
                for (hide_tasks, help) in
                    [(false, false), (true, false), (false, true), (true, true)]
                {
                    let view = View {
                        design,
                        hide_tasks,
                        help,
                        ..View::default()
                    };
                    b.reset();
                    ui::render(&mut b, &d, &view);
                    if !help && width >= 20 && height >= 3 {
                        assert!(
                            lines(&b)
                                .iter()
                                .any(|line| line.contains("Fan 20000 RPM (100%)")),
                            "{width}×{height}, design {design}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn help_explains_the_hotspot_scale() {
    let mut b = Buffer::empty(Rect::new(0, 0, 80, 24));
    ui::render(
        &mut b,
        &fixture(1),
        &View {
            help: true,
            ..View::default()
        },
    );
    let text = lines(&b).join(" ");
    for phrase in [
        "Mirror / Dracula crest / Core heatmap",
        "<70 COOL",
        "70–89 WARM",
        "90–99 HOT",
        "100+ VERY HOT",
        "macOS reports pressure separately.",
    ] {
        assert!(text.contains(phrase));
    }
}

#[test]
fn battery_gauges_are_read_with_the_gpu_clock() {
    let mut monitor = Monitor::new();
    let mut d = Data::default();
    let mut reads = Vec::new();
    for tick in 0..9 {
        let due = monitor.ticks_to_clock == 0;
        // No gauge reports 200. Keep that, or a failed reading, until the next is due.
        let last = (tick % 2 == 0).then_some(200);
        d.thermal.battery = last;
        let reads_before = monitor.sensors.battery_reads.get();
        monitor.update(&mut d, &View::default(), false);
        let reads_now = monitor.sensors.battery_reads.get() - reads_before;
        assert_eq!(reads_now, usize::from(due));
        if due {
            reads.push(tick);
            assert_ne!(d.thermal.battery, Some(200));
        } else {
            assert_eq!(d.thermal.battery, last);
        }
    }
    assert_eq!(reads[2] - reads[1], 4);
}

#[test]
fn no_false_zero() {
    let mut d = fixture(4);
    d.history.back_mut().unwrap().gpu = None;
    let text = ui::snapshot(&d);
    assert!(text.contains("Hotspot —") && text.contains("UNKNOWN") && text.contains("GPU —"));
}
#[test]
fn sorting() {
    let mut d = fixture(1);
    d.sort(true);
    assert!(d.procs.windows(2).all(|p| p[0].mem >= p[1].mem));
    d.sort(false);
    assert!(d.procs.windows(2).all(|p| p[0].cpu >= p[1].cpu));
}

#[test]
fn sort_header_tracks_the_active_column() {
    use ratatui::style::Modifier;

    for design in 0..3 {
        let mut d = fixture(1);
        let mut v = View {
            design,
            ..View::default()
        };
        let area = Rect::new(0, 0, 76, 22);
        for (expected, active, inactive) in [
            ("    MEM    ↓ CPU%", "CPU%", "MEM"),
            ("  ↓ MEM      CPU%", "MEM", "CPU%"),
        ] {
            let mut b = Buffer::empty(area);
            ui::render(&mut b, &d, &v);
            let rows = lines(&b);
            let y = rows.iter().position(|r| r.contains("PROGRAM")).unwrap();
            let header = &rows[y];
            assert!(header.contains(expected), "{header}");
            let cell = |label: &str| {
                let (prefix, _) = header.rsplit_once(label).unwrap();
                &b[(prefix.chars().count() as u16, y as u16)]
            };
            assert!(cell(active).modifier.contains(Modifier::BOLD));
            assert!(!cell(inactive).modifier.contains(Modifier::BOLD));
            assert_ne!(cell(active).fg, cell(inactive).fg);
            assert_eq!(cell(active).fg, cell("↓").fg);
            let key = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE);
            v.key(key, &mut d, ui::task_rows(area, &v));
        }
    }
}

#[test]
fn compact_splits_keep_readings_and_hide_processes() {
    for (w, h) in [
        (1, 1),
        (32, 8),
        (36, 16),
        (42, 18),
        (55, 33),
        (75, 22),
        (80, 21),
        (76, 22),
        (98, 28),
        (120, 40),
        (240, 80),
    ] {
        for design in 0..3 {
            let v = View {
                design,
                ..View::default()
            };
            let mut b = Buffer::empty(Rect::new(0, 0, w, h));
            ui::render(&mut b, &fixture(3), &v);
            let text = lines(&b).join(" ");
            if w >= 32 && h >= 8 {
                assert!(text.contains("CRITICAL") && text.contains("GPU"));
            }
            if w >= 36 && h >= 16 {
                assert!(
                    text.contains(" mem ") && text.contains(" net ") && text.contains("q quit")
                );
            }
            assert_eq!(text.contains(" proc "), ui::shows_tasks(b.area, &v));
            ui::render(
                &mut b,
                &fixture(1),
                &View {
                    design,
                    help: true,
                    ..View::default()
                },
            );
        }
    }
}

#[test]
fn control_keys_do_not_trigger_plain_shortcuts_or_enter_filter_text() {
    let mut d = fixture(0);
    let mut v = View::default();
    let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
    for c in ['s', 'q', 'p', 'g'] {
        assert!(!v.key(ctrl(c), &mut d, 8));
    }
    assert!(!v.sort_mem && !v.hide_tasks);
    assert_eq!(v.graph, Graph::Mirror);
    v.editing = true;
    v.filter = "nodé".into();
    assert!(!v.key(ctrl('h'), &mut d, 8));
    assert!(!v.key(ctrl('a'), &mut d, 8));
    assert_eq!(v.filter, "nod");
    assert!(!v.key(ctrl('u'), &mut d, 8));
    assert!(v.filter.is_empty() && v.editing);
    assert!(v.key(ctrl('c'), &mut d, 8));
}

#[test]
fn keyboard_filter_scroll_and_pause() {
    use KeyCode::*;
    let mut d = fixture(0);
    let mut v = View::default();
    let send =
        |key, v: &mut View, d: &mut Data| v.key(KeyEvent::new(key, KeyModifiers::NONE), d, 8);
    for key in [End, Up, Home, PageDown] {
        assert!(!send(key, &mut v, &mut d));
    }
    assert_eq!(v.scroll, 8);
    for c in "/GHOST".chars() {
        assert!(!send(Char(c), &mut v, &mut d));
    }
    assert_eq!(v.scroll, 0);
    assert_eq!(d.procs.iter().filter(|t| v.matches(t)).count(), 1);
    send(Enter, &mut v, &mut d);
    assert!(!v.editing && !v.filter.is_empty());
    assert!(!send(Esc, &mut v, &mut d));
    assert!(v.filter.is_empty());
    for c in "/103".chars() {
        send(Char(c), &mut v, &mut d);
    }
    assert!(v.matches(&d.procs[0]));
    for key in [Esc, Char(' '), Char('e'), Char('?')] {
        send(key, &mut v, &mut d);
    }
    assert!(v.paused && v.help && v.eco);
    assert_eq!(v.interval().as_secs(), 2);
    assert!(!send(Esc, &mut v, &mut d));
    assert!(!v.help);
    assert!(send(Char('q'), &mut v, &mut d));
}

#[test]
fn short_windows_show_every_core() {
    for graph in [Graph::Mirror, Graph::Crest, Graph::Heatmap] {
        for design in [0, 1] {
            for count in [10, 14, 16, 24, 32] {
                let mut d = Data {
                    cores: vec![100; count],
                    ..Data::default()
                };
                d.record(Point::default());
                let mut b = Buffer::empty(Rect::new(0, 0, 76, 22));
                ui::render(
                    &mut b,
                    &d,
                    &View {
                        design,
                        graph,
                        ..View::default()
                    },
                );
                let skip_legend = if graph == Graph::Heatmap { 2 } else { 0 };
                let text = lines(&b)[skip_legend..].join("\n");
                assert_eq!(text.matches("100%").count(), count, "{text}");
                assert!(text.contains(&format!("C{}", count - 1)));
                assert!(!text.contains("%C"));
                if graph == Graph::Heatmap {
                    assert_eq!(text.matches('▇').count(), count, "{text}");
                }
            }
        }
    }
}

#[test]
fn unavailable_process_data_and_network_rates_are_not_zeroes() {
    let mut d = fixture(0);
    d.procs.truncate(2);
    d.procs[0].cpu = None;
    d.procs[0].mem = 0;
    d.procs[1].cpu = Some(0.);
    d.sort(false);
    assert_eq!(d.procs[0].cpu, Some(0.));
    let point = d.history.back_mut().unwrap();
    point.down = None;
    point.up = Some(0);
    let mut b = Buffer::empty(Rect::new(0, 0, 76, 22));
    ui::render(&mut b, &d, &View::default());
    let rows = lines(&b);
    let rustc = rows.iter().find(|s| s.contains("rustc")).unwrap();
    assert!(rustc.contains("—         —"));
    assert!(rows.iter().any(|s| s.contains("↓ —")));
    assert!(rows.iter().any(|s| s.contains("↑ 0 B/s")));
}

#[test]
fn scrolling_and_filtering_survive_a_resize() {
    let mut d = fixture(1);
    let mut v = View::default();
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    v.key(key(KeyCode::End), &mut d, 8);
    v.key(key(KeyCode::Up), &mut d, 12);
    assert_eq!(v.scroll, d.procs.len() - 13);
    d.procs[0].name = "Éditeur".into();
    for ch in "/ÉDI".chars() {
        v.key(key(KeyCode::Char(ch)), &mut d, 12);
    }
    assert_eq!(v.task_count(&d), 1);
    assert!(v.matches(&d.procs[0]));
}
