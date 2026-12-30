//! Ground-truth accuracy test against real local EFT TRADING strip fixtures.
//!
//! Fixtures under `tests/capture-fixtures/` are gitignored; when absent (e.g. CI)
//! this test skips cleanly so builds stay green across Windows and Linux.

#[cfg(windows)]
mod fixture_tests {
    use eft_hq::recognition::{recognize_trading_frame, TRADERS};
    use std::fs::File;
    use std::path::Path;

    fn load_png_bgra(path: &Path) -> (u32, u32, Vec<u8>) {
        let decoder = png::Decoder::new(File::open(path).expect("open fixture png"));
        let mut reader = decoder.read_info().expect("read png info");
        let mut buf = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).expect("decode png frame");
        let bytes = &buf[..info.buffer_size()];
        let (w, h) = (info.width, info.height);
        let mut bgra = vec![255u8; (w as usize) * (h as usize) * 4];
        match info.color_type {
            png::ColorType::Rgba => {
                for i in 0..(w as usize * h as usize) {
                    bgra[i * 4] = bytes[i * 4 + 2];
                    bgra[i * 4 + 1] = bytes[i * 4 + 1];
                    bgra[i * 4 + 2] = bytes[i * 4];
                    bgra[i * 4 + 3] = bytes[i * 4 + 3];
                }
            }
            png::ColorType::Rgb => {
                for i in 0..(w as usize * h as usize) {
                    bgra[i * 4] = bytes[i * 3 + 2];
                    bgra[i * 4 + 1] = bytes[i * 3 + 1];
                    bgra[i * 4 + 2] = bytes[i * 3];
                    bgra[i * 4 + 3] = 255;
                }
            }
            other => panic!("unsupported fixture color type: {:?}", other),
        }
        (w, h, bgra)
    }

    #[test]
    fn trading_strip_fixtures_ground_truth() {
        let fixtures = [
            "tests/capture-fixtures/trader-strip-skier-selected.png",
            "tests/capture-fixtures/trader-strip-peacekeeper-selected.png",
        ];
        let expected_reps: [Option<f64>; 9] = [
            Some(0.70), // Prapor
            Some(0.60), // Therapist
            Some(0.27), // Fence
            Some(0.20), // Skier
            Some(0.40), // Peacekeeper
            Some(0.60), // Mechanic
            Some(0.95), // Ragman
            Some(0.70), // Jaeger
            None,       // Ref (locked)
        ];
        let expected_lls: [i64; 9] = [2, 2, 1, 1, 1, 2, 2, 2, 1];
        let expected_wallet = (3_884_008u64, 6_256u64, 1_197u64);
        let expected_level = Some(17i64);

        let mut tested = 0usize;
        for fpath in fixtures {
            let p = Path::new(fpath);
            if !p.exists() {
                println!("SKIP (fixture absent): {}", fpath);
                continue;
            }
            tested += 1;
            let (w, h, bgra) = load_png_bgra(p);
            let layout = eft_hq::recognition::detect_strip_layout(w, h, &bgra);
            println!("=== {} ({}x{}) layout={:?} ===", fpath, w, h, layout);
            let parsed = recognize_trading_frame(w, h, &bgra)
                .unwrap_or_else(|e| panic!("{} failed: {}", fpath, e));
            let mut rep_ok = 0usize;
            let mut ll_ok = 0usize;
            for (i, &name) in TRADERS.iter().enumerate() {
                let r = &parsed.traders[i];
                let exp_r = expected_reps[i];
                let exp_l = expected_lls[i];
                let r_match = match (r.rep, exp_r) {
                    (Some(a), Some(b)) => (a - b).abs() < 0.005,
                    (None, None) => true,
                    _ => false,
                };
                let l_match = r.ll == Some(exp_l);
                if r_match {
                    rep_ok += 1;
                }
                if l_match {
                    ll_ok += 1;
                }
                println!(
                    "  {:12} rep={:?} (exp {:?}, {})  ll={:?} (exp {}, {})  locked={}",
                    name,
                    r.rep,
                    exp_r,
                    if r_match { "OK" } else { "MISS" },
                    r.ll,
                    exp_l,
                    if l_match { "OK" } else { "MISS" },
                    r.locked
                );
            }
            let wallet_ok = parsed
                .wallet
                .as_ref()
                .map(|wl| (wl.rub, wl.eur, wl.usd) == expected_wallet)
                .unwrap_or(false);
            println!(
                "  WALLET: {:?} (exp {:?}, {})",
                parsed.wallet,
                expected_wallet,
                if wallet_ok { "OK" } else { "MISS" }
            );
            let level_ok = parsed.level == expected_level;
            println!(
                "  LEVEL: {:?} (exp {:?}, {})",
                parsed.level,
                expected_level,
                if level_ok { "OK" } else { "MISS" }
            );
            println!(
                "  SUMMARY: reps {}/9, lls {}/9, wallet {}, level {}",
                rep_ok,
                ll_ok,
                if wallet_ok { "OK" } else { "MISS" },
                if level_ok { "OK" } else { "MISS" }
            );
            assert_eq!(rep_ok, 9, "{}: expected 9/9 exact reps", fpath);
            assert_eq!(ll_ok, 9, "{}: expected 9/9 exact LLs", fpath);
            assert!(wallet_ok, "{}: wallet mismatch: {:?}", fpath, parsed.wallet);
            assert_eq!(parsed.level, expected_level, "{}: level mismatch", fpath);

            // Also verify full-frame 2560x1440 placement (strip at top, dark content below).
            let (fw, fh) = (2560u32, 1440u32);
            let mut full = vec![24u8; (fw as usize) * (fh as usize) * 4];
            for px in full.chunks_exact_mut(4) {
                px[3] = 255;
            }
            let copy_w = w.min(fw) as usize;
            let copy_h = h.min(fh) as usize;
            for y in 0..copy_h {
                let src = &bgra[y * (w as usize) * 4..y * (w as usize) * 4 + copy_w * 4];
                let dst = &mut full[y * (fw as usize) * 4..y * (fw as usize) * 4 + copy_w * 4];
                dst.copy_from_slice(src);
            }
            let fp = recognize_trading_frame(fw, fh, &full)
                .unwrap_or_else(|e| panic!("{} (embedded 1440p) failed: {}", fpath, e));
            let f_rep_ok = (0..9)
                .filter(|&i| match (fp.traders[i].rep, expected_reps[i]) {
                    (Some(a), Some(b)) => (a - b).abs() < 0.005,
                    (None, None) => true,
                    _ => false,
                })
                .count();
            let f_ll_ok = (0..9)
                .filter(|&i| fp.traders[i].ll == Some(expected_lls[i]))
                .count();
            let f_wallet_ok = fp
                .wallet
                .as_ref()
                .map(|wl| (wl.rub, wl.eur, wl.usd) == expected_wallet)
                .unwrap_or(false);
            println!(
                "  1440p embedded: reps {}/9, lls {}/9, wallet {}, level {:?}",
                f_rep_ok,
                f_ll_ok,
                if f_wallet_ok { "OK" } else { "MISS" },
                fp.level
            );
            assert_eq!(f_rep_ok, 9, "{} (1440p): rep mismatch", fpath);
            assert_eq!(f_ll_ok, 9, "{} (1440p): ll mismatch", fpath);
            assert!(f_wallet_ok, "{} (1440p): wallet mismatch: {:?}", fpath, fp.wallet);
            assert_eq!(fp.level, expected_level, "{} (1440p): level mismatch", fpath);
        }

        if tested == 0 {
            println!("SKIP: no local capture fixtures found.");
        }
    }

    #[test]
    fn trading_full_frame_2560x1440_ground_truth() {
        let fpath = "tests/capture-fixtures/trading-full-2560x1440.png";
        let p = Path::new(fpath);
        if !p.exists() {
            println!("SKIP (fixture absent): {}", fpath);
            return;
        }
        let (w, h, bgra) = load_png_bgra(p);
        assert_eq!((w, h), (2560, 1440), "expected full-frame 2560x1440 fixture");
        let parsed = recognize_trading_frame(w, h, &bgra)
            .unwrap_or_else(|e| panic!("{} failed: {}", fpath, e));

        let expected_reps: [Option<f64>; 9] = [
            Some(0.90), // Prapor (rendered; previously misread as "øqø")
            Some(0.70), // Therapist
            Some(0.28), // Fence
            Some(0.20), // Skier (selected)
            Some(0.50), // Peacekeeper
            Some(0.60), // Mechanic
            Some(0.95), // Ragman
            Some(0.70), // Jaeger
            None,       // Ref (locked)
        ];
        let mut rep_ok = 0usize;
        for (i, &name) in TRADERS.iter().enumerate() {
            let r = &parsed.traders[i];
            let exp_r = expected_reps[i];
            let ok = match (r.rep, exp_r) {
                (Some(a), Some(b)) => (a - b).abs() < 0.005,
                (None, None) => true,
                _ => false,
            };
            if ok {
                rep_ok += 1;
            }
            println!(
                "  {:12} rep={:?} (exp {:?}, {})  ll={:?}  locked={}",
                name,
                r.rep,
                exp_r,
                if ok { "OK" } else { "MISS" },
                r.ll,
                r.locked
            );
        }
        println!(
            "  FULL 1440p SUMMARY: reps {}/9, lls {}/9, level={:?}, wallet={:?}",
            rep_ok, parsed.lls_count, parsed.level, parsed.wallet
        );
        assert_eq!(rep_ok, 9, "{}: expected 9/9 exact reps including Prapor 0.90", fpath);
        assert_eq!(parsed.level, Some(18), "{}: expected player level 18", fpath);
        assert!(parsed.traders[8].locked, "{}: expected Ref locked", fpath);
        assert!(parsed.lls_count >= 8, "{}: expected >= 8/9 LLs", fpath);
    }

    /// Minimal 5x7 uppercase bitmap font for deterministic synthetic WinRT OCR tests.
    fn glyph_5x7(c: char) -> [u8; 7] {
        match c.to_ascii_uppercase() {
            'A' => [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
            'B' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110],
            'C' => [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110],
            'D' => [0b11100, 0b10010, 0b10001, 0b10001, 0b10001, 0b10010, 0b11100],
            'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
            'F' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000],
            'G' => [0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01110],
            'H' => [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
            'I' => [0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
            'J' => [0b00111, 0b00010, 0b00010, 0b00010, 0b10010, 0b10010, 0b01100],
            'K' => [0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001],
            'L' => [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111],
            'M' => [0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001],
            'N' => [0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001],
            'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
            'P' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000],
            'Q' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101],
            'R' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001],
            'S' => [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110],
            'T' => [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
            'U' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
            'V' => [0b10001, 0b10001, 0b10001, 0b01010, 0b01010, 0b00100, 0b00100],
            'W' => [0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001],
            'X' => [0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001],
            'Y' => [0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100],
            'Z' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111],
            '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
            '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
            '2' => [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111],
            '3' => [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110],
            '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
            '5' => [0b11111, 0b10000, 0b10000, 0b11110, 0b00001, 0b00001, 0b11110],
            '6' => [0b01110, 0b10000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
            '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
            '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
            '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001, 0b01110],
            '.' => [0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00100, 0b00100],
            '-' => [0b00000, 0b00000, 0b00000, 0b11111, 0b00000, 0b00000, 0b00000],
            ':' => [0b00000, 0b00100, 0b00100, 0b00000, 0b00100, 0b00100, 0b00000],
            _ => [0; 7],
        }
    }

    fn fill_rect_bgra(buf: &mut [u8], w: u32, h: u32, x0: u32, y0: u32, x1: u32, y1: u32, r: u8, g: u8, b: u8) {
        for y in y0.min(h)..y1.min(h) {
            for x in x0.min(w)..x1.min(w) {
                let idx = ((y * w + x) * 4) as usize;
                buf[idx] = b;
                buf[idx + 1] = g;
                buf[idx + 2] = r;
                buf[idx + 3] = 255;
            }
        }
    }

    fn draw_text_5x7(buf: &mut [u8], w: u32, h: u32, x0: u32, y0: u32, scale: u32, text: &str, r: u8, g: u8, b: u8) {
        let mut cursor_x = x0;
        for ch in text.chars() {
            if ch == ' ' {
                cursor_x += 4 * scale;
                continue;
            }
            let rows = glyph_5x7(ch);
            for (ry, &bits) in rows.iter().enumerate() {
                for rx in 0..5u32 {
                    if (bits >> (4 - rx)) & 1 == 1 {
                        fill_rect_bgra(
                            buf,
                            w,
                            h,
                            cursor_x + rx * scale,
                            y0 + ry as u32 * scale,
                            cursor_x + (rx + 1) * scale,
                            y0 + (ry as u32 + 1) * scale,
                            r,
                            g,
                            b,
                        );
                    }
                }
            }
            cursor_x += 6 * scale;
        }
    }

    fn build_synthetic_tasks_frame(detail: bool, selected_col: usize) -> (u32, u32, Vec<u8>) {
        let (w, h) = (1920u32, 1080u32);
        let mut bgra = vec![0u8; (w as usize) * (h as usize) * 4];
        fill_rect_bgra(&mut bgra, w, h, 0, 0, w, h, 20, 26, 34);

        // Top tabs: TASKS active
        fill_rect_bgra(&mut bgra, w, h, 10, 10, 163, 48, 30, 38, 46);
        fill_rect_bgra(&mut bgra, w, h, 182, 10, 316, 48, 155, 162, 168);
        fill_rect_bgra(&mut bgra, w, h, 336, 10, 470, 48, 30, 38, 46);
        fill_rect_bgra(&mut bgra, w, h, 499, 10, 1382, 48, 36, 52, 68);
        // Bright horizontal divider below tabs so detect_strip_layout calibrates strip_y0=54
        fill_rect_bgra(&mut bgra, w, h, 30, 54, 1200, 56, 190, 196, 202);

        // 9-trader strip calibrated for 1080p (scale = 0.75, stride = 125.0, card_x0 = 11.25)
        let s = 0.75f32;
        let stride = 166.67 * s;
        let x0_base = 15.0 * s;
        for i in 0..9 {
            let cx = (x0_base + i as f32 * stride).round() as u32;
            let cw = (156.0 * s).round() as u32;
            // Portrait region
            fill_rect_bgra(&mut bgra, w, h, cx, 62, cx + cw, 174, 72, 80, 90);
            // Dark separator gap immediately left of each card
            if cx >= 4 {
                fill_rect_bgra(&mut bgra, w, h, cx - 4, 62, cx, 174, 10, 12, 16);
            }
            // Footer highlight for selected trader
            if i == selected_col {
                fill_rect_bgra(&mut bgra, w, h, cx, 176, cx + cw, 212, 198, 194, 175);
            } else {
                fill_rect_bgra(&mut bgra, w, h, cx, 176, cx + cw, 212, 34, 40, 48);
            }
        }

        if detail {
            // Left list column background
            fill_rect_bgra(&mut bgra, w, h, 58, 216, 845, 950, 24, 30, 38);
            // Right detail card
            fill_rect_bgra(&mut bgra, w, h, 864, 216, 1824, 918, 28, 36, 44);
            // Title line in x=0.45..0.93, y=0.20..0.34
            draw_text_5x7(&mut bgra, w, h, 930, 270, 5, "DEBUT", 235, 238, 242);
            // Context line in case strip trader fallback is exercised
            draw_text_5x7(&mut bgra, w, h, 930, 195, 3, "PRAPOR", 220, 224, 230);
        } else {
            // Task list panel in x=0.03..0.50, y=0.20..0.88
            fill_rect_bgra(&mut bgra, w, h, 58, 216, 960, 950, 24, 30, 38);
            draw_text_5x7(&mut bgra, w, h, 120, 260, 5, "DEBUT", 235, 238, 242);
            draw_text_5x7(&mut bgra, w, h, 120, 360, 5, "CHECKING", 235, 238, 242);
        }

        (w, h, bgra)
    }

    #[test]
    fn synthetic_tasks_frames_run_real_winrt_ocr() {
        use eft_hq::capture::{classify_frame, CapturedFrame, ScreenKind};
        use eft_hq::recognition::{recognize_task_detail_frame, recognize_tasks_list_frame};

        let (dw, dh, dbgra) = build_synthetic_tasks_frame(true, 0);
        let dframe = CapturedFrame { width: dw, height: dh, bgra: dbgra.clone() };
        assert_eq!(classify_frame(&dframe), Some(ScreenKind::TaskDetail));
        let d_res = recognize_task_detail_frame(dw, dh, &dbgra);
        println!("SYNTHETIC TASK_DETAIL WinRT OCR result: {:?}", d_res);

        let (lw, lh, lbgra) = build_synthetic_tasks_frame(false, 0);
        let lframe = CapturedFrame { width: lw, height: lh, bgra: lbgra.clone() };
        assert_eq!(classify_frame(&lframe), Some(ScreenKind::TasksList));
        let l_res = recognize_tasks_list_frame(lw, lh, &lbgra);
        println!("SYNTHETIC TASKS_LIST WinRT OCR result: {:?}", l_res);

        let d = d_res.expect("WinRT OCR should parse synthetic TASK_DETAIL frame");
        assert_eq!(d.trader, "Prapor");
        assert!(
            d.name.eq_ignore_ascii_case("DEBUT"),
            "expected DEBUT from synthetic TASK_DETAIL, got {:?}",
            d
        );

        let list = l_res.expect("WinRT OCR should parse synthetic TASKS_LIST frame");
        assert!(
            list.iter().any(|r| r.trader == "Prapor" && r.name.eq_ignore_ascii_case("DEBUT")),
            "expected Prapor/DEBUT in synthetic TASKS_LIST, got {:?}",
            list
        );
    }

    fn build_synthetic_hideout_frame(station: &str, badge_text: &str, footer_text: &str) -> (u32, u32, Vec<u8>) {
        let (w, h) = (1920u32, 1080u32);
        let mut bgra = vec![0u8; (w as usize) * (h as usize) * 4];
        // Dim hideout 3D viewport background
        fill_rect_bgra(&mut bgra, w, h, 0, 0, w, h, 16, 15, 11);
        // Dark neutral top chrome bar
        fill_rect_bgra(&mut bgra, w, h, 0, 0, w, 58, 22, 20, 15);
        // Top-left HIDEOUT hexagon emblem + title anchor
        fill_rect_bgra(&mut bgra, w, h, 20, 22, 62, 82, 220, 215, 200);
        fill_rect_bgra(&mut bgra, w, h, 76, 40, 195, 66, 215, 210, 195);
        // Bottom station-cards strip
        fill_rect_bgra(&mut bgra, w, h, 0, 960, w, 1044, 24, 22, 18);
        for i in 0..6 {
            let x = 120 + i * 280;
            fill_rect_bgra(&mut bgra, w, h, x, 982, x + 110, 1004, 210, 205, 195);
            fill_rect_bgra(&mut bgra, w, h, x + 10, 1012, x + 80, 1026, 155, 150, 140);
        }
        // Bottom nav bar: inactive MAIN MENU, bright HIDEOUT, inactive CHARACTER
        fill_rect_bgra(&mut bgra, w, h, 10, 1046, 140, 1078, 36, 36, 33);
        fill_rect_bgra(&mut bgra, w, h, 154, 1046, 268, 1078, 128, 126, 116);
        fill_rect_bgra(&mut bgra, w, h, 786, 1046, 940, 1078, 36, 36, 33);
        // Right-side EFT station detail panel (matching real 2558x1439 normalized geometry)
        let (px0, py0, px1, py1) = (952u32, 82u32, 1898u32, 928u32);
        fill_rect_bgra(&mut bgra, w, h, px0, py0, px1, py1, 12, 12, 12);
        fill_rect_bgra(&mut bgra, w, h, px0 + 1, py0 + 1, px1, py0 + 142, 28, 28, 28);
        // 1px neutral-gray outer border (matching real EFT panel border lum=92)
        fill_rect_bgra(&mut bgra, w, h, px0, py0, px1 + 1, py0 + 1, 92, 92, 92);
        fill_rect_bgra(&mut bgra, w, h, px0, py1, px1 + 1, py1 + 1, 92, 92, 92);
        fill_rect_bgra(&mut bgra, w, h, px0, py0, px0 + 1, py1 + 1, 92, 92, 92);
        fill_rect_bgra(&mut bgra, w, h, px1, py0, px1 + 1, py1 + 1, 92, 92, 92);
        // Red close X button at top-right of panel header
        fill_rect_bgra(&mut bgra, w, h, px1 - 26, py0 + 8, px1 - 10, py0 + 24, 120, 32, 32);
        // Station title inside header title_rect (x=px0+0.112*pw, y=py0+0.025*pw)
        draw_text_5x7(&mut bgra, w, h, px0 + 124, py0 + 48, 5, station, 235, 238, 242);
        // Icon badge numeral inside badge_rect (x=px0+0.055*pw..0.109*pw, y=py0+0.076*pw..0.118*pw).
        // Use unslashed '0' matching EFT's actual badge font (the 5x7 test font slashes '0').
        let mut bx = px0 + 62;
        let by = py0 + 82;
        for ch in badge_text.chars() {
            let rows = if ch == '0' {
                [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110]
            } else {
                glyph_5x7(ch)
            };
            let sc = 3u32;
            for (ry, &bits) in rows.iter().enumerate() {
                for rx in 0..5u32 {
                    if (bits >> (4 - rx)) & 1 == 1 {
                        fill_rect_bgra(
                            &mut bgra,
                            w,
                            h,
                            bx + rx * sc,
                            by + ry as u32 * sc,
                            bx + (rx + 1) * sc,
                            by + (ry as u32 + 1) * sc,
                            235,
                            238,
                            242,
                        );
                    }
                }
            }
            bx += 6 * sc;
        }
        // Decoy footer "LEVEL N" (viewed/next tab — MUST NEVER be recorded!)
        draw_text_5x7(&mut bgra, w, h, px0 + 360, py1 - 40, 4, footer_text, 230, 234, 240);
        (w, h, bgra)
    }

    #[test]
    fn synthetic_hideout_frame_runs_real_winrt_ocr_and_confirms() {
        use eft_hq::capture::{classify_frame, region_hash, CaptureWorkItem, CapturedFrame, ScreenKind};
        use eft_hq::recognition::{
            process_capture_item_with_all_confirmers, recognize_hideout_frame,
            HideoutLevelConfirmer, QuestNameConfirmer, StandingsConfirmer, WalletConfirmer,
            HIDEOUT_LEVEL_NOT_CONFIRMED_REASON,
        };
        use eft_hq::state;

        // Heating badge 02 with decoy footer LEVEL 3 -> must record 2, NEVER 3.
        let (hw, hh, hbgra) = build_synthetic_hideout_frame("HEATING", "02", "LEVEL 3");
        let hframe = CapturedFrame { width: hw, height: hh, bgra: hbgra.clone() };
        assert_eq!(classify_frame(&hframe), Some(ScreenKind::Hideout));
        let h_res = recognize_hideout_frame(hw, hh, &hbgra);
        println!("SYNTHETIC HIDEOUT (Heating badge=02 footer=LEVEL 3) WinRT OCR result: {:?}", h_res);
        if h_res.is_err() {
            let dbg_dir = std::env::temp_dir().join(format!("eft-hq-hideout-dbg-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dbg_dir);
            let item = CaptureWorkItem {
                screen: ScreenKind::Hideout,
                frame: hframe.clone(),
                region_hash: 0,
                captured_utc: "2026-12-29T06:10:00Z".into(),
            };
            let _ = eft_hq::recognition::process_capture_item(&dbg_dir, &item);
            if let Ok(log) = std::fs::read_to_string(dbg_dir.join("capture.log")) {
                println!("HIDEOUT DEBUG LOG: {}", log);
            }
            let _ = std::fs::remove_dir_all(&dbg_dir);
        }
        let readings = h_res.expect("WinRT OCR should parse synthetic HIDEOUT Heating frame");
        assert_eq!(readings.len(), 1);
        assert_eq!(readings[0].station, "Heating");
        assert_eq!(readings[0].level, 2);

        // Medstation badge 01 with decoy footer LEVEL 2 -> must record 1, NEVER 2.
        let (mw, mh, mbgra) = build_synthetic_hideout_frame("MEDSTATION", "01", "LEVEL 2");
        let mframe = CapturedFrame { width: mw, height: mh, bgra: mbgra.clone() };
        assert_eq!(classify_frame(&mframe), Some(ScreenKind::Hideout));
        let m_res = recognize_hideout_frame(mw, mh, &mbgra);
        println!("SYNTHETIC HIDEOUT (Medstation badge=01 footer=LEVEL 2) WinRT OCR result: {:?}", m_res);
        let m_readings = m_res.expect("WinRT OCR should parse synthetic HIDEOUT Medstation frame");
        assert_eq!(m_readings.len(), 1);
        assert_eq!(m_readings[0].station, "Medstation");
        assert_eq!(m_readings[0].level, 1);

        let dir = std::env::temp_dir().join(format!("eft-hq-hideout-fixture-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut wc = WalletConfirmer::new();
        let mut sconf = StandingsConfirmer::new();
        let mut qc = QuestNameConfirmer::new();
        let mut hc = HideoutLevelConfirmer::new();

        let h_item_1 = CaptureWorkItem {
            screen: ScreenKind::Hideout,
            frame: hframe.clone(),
            region_hash: region_hash(&hframe, ScreenKind::Hideout),
            captured_utc: "2026-12-29T06:10:00Z".into(),
        };
        let h_item_2 = CaptureWorkItem {
            captured_utc: "2026-12-29T06:10:02Z".into(),
            ..h_item_1.clone()
        };

        let out1 = process_capture_item_with_all_confirmers(&dir, &h_item_1, &mut wc, &mut qc, &mut hc, &mut sconf);
        assert!(!out1.accepted && !out1.updated);
        assert_eq!(out1.reason.as_deref(), Some(HIDEOUT_LEVEL_NOT_CONFIRMED_REASON));
        assert!(state::load_manual(&dir).hideout_levels.is_empty());

        let out2 = process_capture_item_with_all_confirmers(&dir, &h_item_2, &mut wc, &mut qc, &mut hc, &mut sconf);
        assert!(out2.accepted && out2.updated);
        let manual_after_h = state::load_manual(&dir);
        assert_eq!(manual_after_h.hideout_levels.get("Heating").map(|s| s.level), Some(2));
        assert_eq!(
            manual_after_h.hideout_levels.get("Heating").and_then(|s| s.source.as_deref()),
            Some("capture")
        );

        // Partial read for a different station must leave Heating intact!
        let m_item_1 = CaptureWorkItem {
            screen: ScreenKind::Hideout,
            frame: mframe.clone(),
            region_hash: region_hash(&mframe, ScreenKind::Hideout),
            captured_utc: "2026-12-29T06:10:04Z".into(),
        };
        let m_item_2 = CaptureWorkItem {
            captured_utc: "2026-12-29T06:10:06Z".into(),
            ..m_item_1.clone()
        };
        let mout1 = process_capture_item_with_all_confirmers(&dir, &m_item_1, &mut wc, &mut qc, &mut hc, &mut sconf);
        assert!(!mout1.accepted && !mout1.updated);
        let mout2 = process_capture_item_with_all_confirmers(&dir, &m_item_2, &mut wc, &mut qc, &mut hc, &mut sconf);
        assert!(mout2.accepted && mout2.updated);

        let manual_after_m = state::load_manual(&dir);
        assert_eq!(manual_after_m.hideout_levels.get("Heating").map(|s| s.level), Some(2));
        assert_eq!(manual_after_m.hideout_levels.get("Medstation").map(|s| s.level), Some(1));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hideout_miss_probe_logs_station_name_on_unclassified_frame() {
        use eft_hq::capture::{classify_frame, CapturedFrame};
        use eft_hq::recognition::log_hideout_miss_if_found;

        let (w, h) = (1280u32, 720u32);
        let mut bgra = vec![24u8; (w as usize) * (h as usize) * 4];
        for px in bgra.chunks_exact_mut(4) {
            px[3] = 255;
        }
        draw_text_5x7(&mut bgra, w, h, 180, 260, 5, "SECURITY", 235, 238, 242);
        let frame = CapturedFrame { width: w, height: h, bgra: bgra.clone() };
        assert_eq!(classify_frame(&frame), None);

        let dir = std::env::temp_dir().join(format!("eft-hq-hideout-miss-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let hit = log_hideout_miss_if_found(&dir, w, h, &bgra, "2026-12-29T07:05:00Z");
        println!("HIDEOUT-MISS PROBE HIT: {:?}", hit);
        let (station, snippet) = hit.expect("probe should detect SECURITY on unclassified frame");
        assert_eq!(station, "Security");
        assert!(!snippet.is_empty());

        let log = std::fs::read_to_string(dir.join("capture.log")).unwrap();
        assert!(log.contains("2026-12-29T07:05:00Z HIDEOUT-MISS station=\"Security\" ocr=\""));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hideout_overview_real_fixture_classifies_and_parses_statuses_without_levels() {
        use eft_hq::capture::{
            classify_frame, is_hideout_detail_frame, CaptureWorkItem, CapturedFrame, ScreenKind,
        };
        use eft_hq::recognition::{
            process_capture_item_with_all_confirmers, recognize_hideout_frame_full,
            HideoutLevelConfirmer, QuestNameConfirmer, StandingsConfirmer, WalletConfirmer,
            HIDEOUT_STATUS_LOCKED, HIDEOUT_STATUS_READY_TO_UPGRADE,
        };
        use eft_hq::state;

        let fpath = "tests/capture-fixtures/hideout-overview-2000x1125.png";
        let p = Path::new(fpath);
        if !p.exists() {
            println!("SKIP (fixture absent): {}", fpath);
            return;
        }
        let (w, h, bgra) = load_png_bgra(p);
        let frame = CapturedFrame {
            width: w,
            height: h,
            bgra: bgra.clone(),
        };
        assert_eq!(classify_frame(&frame), Some(ScreenKind::Hideout));
        assert!(!is_hideout_detail_frame(&frame));

        let read = recognize_hideout_frame_full(w, h, &bgra)
            .expect("WinRT OCR should parse real hideout overview fixture");
        println!("REAL HIDEOUT OVERVIEW READ: {:?}", read);
        assert!(read.levels.is_empty(), "overview must never emit levels: {:?}", read.levels);

        let pairs: Vec<(&str, &str)> = read
            .statuses
            .iter()
            .map(|r| (r.station.as_str(), r.status.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("Rest Space", HIDEOUT_STATUS_READY_TO_UPGRADE),
                ("Air Filtering Unit", HIDEOUT_STATUS_LOCKED),
                ("Booze Generator", HIDEOUT_STATUS_LOCKED),
                ("Cultist Circle", HIDEOUT_STATUS_LOCKED),
                ("Gear Rack", HIDEOUT_STATUS_LOCKED),
                ("Library", HIDEOUT_STATUS_LOCKED),
                ("Solar Power", HIDEOUT_STATUS_LOCKED),
            ]
        );

        let dir = std::env::temp_dir().join(format!("eft-hq-hideout-real-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut wc = WalletConfirmer::new();
        let mut sconf = StandingsConfirmer::new();
        let mut qc = QuestNameConfirmer::new();
        let mut hc = HideoutLevelConfirmer::new();
        let item1 = CaptureWorkItem {
            screen: ScreenKind::Hideout,
            frame: frame.clone(),
            region_hash: 1,
            captured_utc: "2026-12-29T20:16:00Z".into(),
        };
        let item2 = CaptureWorkItem {
            captured_utc: "2026-12-29T20:16:02Z".into(),
            ..item1.clone()
        };
        let o1 = process_capture_item_with_all_confirmers(&dir, &item1, &mut wc, &mut qc, &mut hc, &mut sconf);
        assert!(!o1.accepted && !o1.updated);
        let o2 = process_capture_item_with_all_confirmers(&dir, &item2, &mut wc, &mut qc, &mut hc, &mut sconf);
        assert!(o2.accepted && o2.updated);
        let manual = state::load_manual(&dir);
        assert!(manual.hideout_levels.is_empty());
        assert_eq!(manual.hideout_statuses.len(), 7);
        assert_eq!(
            manual.hideout_statuses.get("Rest Space").map(|s| s.status.as_str()),
            Some(HIDEOUT_STATUS_READY_TO_UPGRADE)
        );
        assert_eq!(
            manual.hideout_statuses.get("Cultist Circle").map(|s| s.status.as_str()),
            Some(HIDEOUT_STATUS_LOCKED)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hideout_detail_real_fixtures_read_badge_not_footer() {
        use eft_hq::capture::{
            classify_frame, find_hideout_detail_panel_rect, is_hideout_detail_frame,
            CaptureWorkItem, CapturedFrame, ScreenKind,
        };
        use eft_hq::recognition::{
            process_capture_item_with_all_confirmers, recognize_hideout_detail_panel,
            recognize_hideout_frame_full, HideoutLevelConfirmer, QuestNameConfirmer,
            StandingsConfirmer, WalletConfirmer,
        };
        use eft_hq::state;

        // 1. Rest Space detail panel crop: badge 02 / footer LEVEL 3 -> record 2.
        let rs_path = Path::new("tests/capture-fixtures/hideout-detail-rest-space-crop-1270x734.png");
        if rs_path.exists() {
            let (w, h, bgra) = load_png_bgra(rs_path);
            let rs = recognize_hideout_detail_panel(w, h, &bgra)
                .expect("should parse Rest Space detail panel header + badge");
            println!("REAL REST SPACE PANEL: {:?}", rs);
            assert_eq!(rs.station, "Rest Space");
            assert_eq!(rs.level, 2, "must record badge 02, NEVER footer LEVEL 3");
        } else {
            println!("SKIP (fixture absent): {:?}", rs_path);
        }

        // 2. Intelligence Center detail panel crop: badge 01 / footer LEVEL 2 -> record 1.
        let ic_path = Path::new("tests/capture-fixtures/hideout-detail-intel-center-crop-1270x1133.png");
        if ic_path.exists() {
            let (w, h, bgra) = load_png_bgra(ic_path);
            let ic = recognize_hideout_detail_panel(w, h, &bgra)
                .expect("should parse Intelligence Center detail panel header + badge");
            println!("REAL INTEL CENTER PANEL: {:?}", ic);
            assert_eq!(ic.station, "Intelligence Center");
            assert_eq!(ic.level, 1, "must record badge 01, NEVER footer LEVEL 2");
        } else {
            println!("SKIP (fixture absent): {:?}", ic_path);
        }

        // 3. Full-screen Intelligence Center frame (2558x1439): full pipeline!
        let full_path = Path::new("tests/capture-fixtures/hideout-detail-intel-center-full-2558x1439.png");
        if !full_path.exists() {
            println!("SKIP (fixture absent): {:?}", full_path);
            return;
        }
        let (w, h, bgra) = load_png_bgra(full_path);
        let frame = CapturedFrame {
            width: w,
            height: h,
            bgra: bgra.clone(),
        };
        assert_eq!(classify_frame(&frame), Some(ScreenKind::Hideout));
        assert!(is_hideout_detail_frame(&frame));
        let panel_rect = find_hideout_detail_panel_rect(w, h, &bgra)
            .expect("should locate right-side detail panel rect");
        println!("REAL INTEL CENTER FULL PANEL RECT: {:?}", panel_rect);
        assert!(panel_rect.0 >= 1250 && panel_rect.0 <= 1290);
        assert!(panel_rect.1 >= 95 && panel_rect.1 <= 125);

        let read = recognize_hideout_frame_full(w, h, &bgra)
            .expect("should parse full-screen Intelligence Center frame");
        println!("REAL INTEL CENTER FULL READ: {:?}", read);
        assert_eq!(read.levels.len(), 1);
        assert_eq!(read.levels[0].station, "Intelligence Center");
        assert_eq!(read.levels[0].level, 1, "must record badge 01, NEVER footer LEVEL 2");
        assert!(
            read.statuses.is_empty(),
            "built-only bottom bar must not emit fake statuses: {:?}",
            read.statuses
        );

        let dir = std::env::temp_dir().join(format!("eft-hq-hideout-ic-full-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut wc = WalletConfirmer::new();
        let mut sconf = StandingsConfirmer::new();
        let mut qc = QuestNameConfirmer::new();
        let mut hc = HideoutLevelConfirmer::new();
        let item1 = CaptureWorkItem {
            screen: ScreenKind::Hideout,
            frame: frame.clone(),
            region_hash: 42,
            captured_utc: "2026-12-29T23:40:00Z".into(),
        };
        let item2 = CaptureWorkItem {
            captured_utc: "2026-12-29T23:40:02Z".into(),
            ..item1.clone()
        };
        let o1 = process_capture_item_with_all_confirmers(&dir, &item1, &mut wc, &mut qc, &mut hc, &mut sconf);
        assert!(!o1.accepted && !o1.updated);
        let o2 = process_capture_item_with_all_confirmers(&dir, &item2, &mut wc, &mut qc, &mut hc, &mut sconf);
        assert!(o2.accepted && o2.updated);
        let manual = state::load_manual(&dir);
        assert_eq!(
            manual.hideout_levels.get("Intelligence Center").map(|s| s.level),
            Some(1)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[derive(Clone, Debug)]
    struct WordBox {
        text: String,
        x0: f32,
        x1: f32,
        y0: f32,
    }

    fn winrt_ocr_word_boxes(bgra: &[u8], width: u32, height: u32) -> Vec<WordBox> {
        use windows::core::HSTRING;
        use windows::Globalization::Language;
        use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
        use windows::Media::Ocr::OcrEngine;
        use windows::Storage::Streams::DataWriter;

        let lang = Language::CreateLanguage(&HSTRING::from("en-US")).unwrap();
        let engine = OcrEngine::TryCreateFromLanguage(&lang).unwrap();
        let writer = DataWriter::new().unwrap();
        writer.WriteBytes(bgra).unwrap();
        let buffer = writer.DetachBuffer().unwrap();
        let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
            &buffer,
            BitmapPixelFormat::Bgra8,
            width as i32,
            height as i32,
            BitmapAlphaMode::Ignore,
        )
        .unwrap();
        let result = engine.RecognizeAsync(&bitmap).unwrap().get().unwrap();
        let lines = result.Lines().unwrap();
        let mut out = Vec::new();
        for i in 0..lines.Size().unwrap() {
            let line = lines.GetAt(i).unwrap();
            let words = line.Words().unwrap();
            for j in 0..words.Size().unwrap() {
                let w = words.GetAt(j).unwrap();
                let br = w.BoundingRect().unwrap();
                out.push(WordBox {
                    text: w.Text().unwrap().to_string_lossy(),
                    x0: br.X,
                    x1: br.X + br.Width,
                    y0: br.Y,
                });
            }
        }
        out
    }

    fn pair_bar_words_spatially(words: &[WordBox], scale: f32) -> Vec<(String, i64)> {
        use eft_hq::recognition::{match_hideout_station_name, parse_hideout_badge_level};

        // Separate candidate badge numerals (strictly "00".."06") from station label tokens.
        let mut badges: Vec<(f32, f32, i64)> = Vec::new();
        let mut label_words: Vec<&WordBox> = Vec::new();
        for wb in words {
            let t = wb.text.trim();
            if t.len() == 2 && t.starts_with('0') {
                if let Some(lvl) = parse_hideout_badge_level(t) {
                    badges.push((wb.x0, wb.y0, lvl));
                    continue;
                }
            }
            if t.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            label_words.push(wb);
        }

        // Group station label words that share the same row and have small whitespace gap.
        label_words.sort_by(|a, b| a.x0.total_cmp(&b.x0));
        let mut groups: Vec<Vec<&WordBox>> = Vec::new();
        for wb in label_words {
            if let Some(last_g) = groups.last_mut() {
                let prev = last_g.last().unwrap();
                if (wb.y0 - prev.y0).abs() < 12.0 * scale
                    && (wb.x0 - prev.x1) < 55.0 * scale
                {
                    last_g.push(wb);
                    continue;
                }
            }
            groups.push(vec![wb]);
        }

        let mut paired = Vec::new();
        for g in groups {
            let phrase = g.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
            let Some(station) = match_hideout_station_name(&phrase).or_else(|| {
                // Handle right-edge clipped "Nutrition Un" -> "Nutrition Unit"
                if phrase.starts_with("Nutrition Un") {
                    Some("Nutrition Unit")
                } else if phrase.starts_with("Lava") && phrase.ends_with('y') {
                    Some("Lavatory")
                } else {
                    None
                }
            }) else {
                continue;
            };
            let nx0 = g[0].x0;
            let ny0 = g[0].y0;
            // Geometric offset measured from real 2558px bars: badge sits at dx ~ -36px, dy ~ +36px (1x).
            let matched = badges.iter().find(|&&(bx, by, _)| {
                let dx = bx - nx0;
                let dy = by - ny0;
                (-48.0 * scale..=-24.0 * scale).contains(&dx)
                    && (24.0 * scale..=48.0 * scale).contains(&dy)
            });
            if let Some(&(_, _, lvl)) = matched {
                paired.push((station.to_string(), lvl));
            }
        }
        paired
    }

    #[test]
    fn hideout_bottom_bar_name_numeral_pairing_both_positions() {
        use eft_hq::recognition::{preprocess_crop_for_ocr, Rect};

        let left_full = Path::new("tests/capture-fixtures/hideout-detail-intel-center-full-2558x1439.png");
        let right_bar = Path::new("tests/capture-fixtures/hideout-bar-right-2545x143.png");
        if !left_full.exists() || !right_bar.exists() {
            println!("SKIP (bottom-bar fixtures absent)");
            return;
        }

        // Left scroll position: Hall of Fame, Heating, Illumination, Intelligence Center,
        // Lavatory, Medstation (occluded by green 39/50 badge), Nutrition Unit.
        let (lw, lh, lbgra) = load_png_bgra(left_full);
        let (lcrop, lcw, lch) = preprocess_crop_for_ocr(
            &lbgra,
            lw,
            lh,
            Rect { x: 0, y: 1260, w: lw, h: 136 },
            2,
            16,
            65,
            205,
        );
        let lwords = winrt_ocr_word_boxes(&lcrop, lcw, lch);
        let lpairs = pair_bar_words_spatially(&lwords, 2.0);
        println!("BAR LEFT PAIRS ({}/7): {:?}", lpairs.len(), lpairs);
        assert_eq!(
            lpairs,
            vec![
                ("Hall of Fame".to_string(), 1),
                ("Heating".to_string(), 1),
                ("Illumination".to_string(), 1),
                ("Intelligence Center".to_string(), 1),
                ("Lavatory".to_string(), 1),
                ("Nutrition Unit".to_string(), 1),
            ],
            "expected 6/7 clean pairs on left scroll (Medstation occluded by green 39/50 badge)"
        );

        // Right scroll position: Lavatory, Medstation, Nutrition Unit,
        // Rest Space (level 2 — occluded by green ! badge), Security,
        // Shooting Range (clipped by green 39/50 badge), Vents.
        let (rw, rh, rbgra) = load_png_bgra(right_bar);
        let (rcrop, rcw, rch) = preprocess_crop_for_ocr(
            &rbgra,
            rw,
            rh,
            Rect { x: 0, y: 0, w: rw, h: rh },
            2,
            16,
            65,
            205,
        );
        let rwords = winrt_ocr_word_boxes(&rcrop, rcw, rch);
        let rpairs = pair_bar_words_spatially(&rwords, 2.0);
        println!("BAR RIGHT PAIRS ({}/7): {:?}", rpairs.len(), rpairs);
        assert_eq!(
            rpairs,
            vec![
                ("Lavatory".to_string(), 1),
                ("Medstation".to_string(), 1),
                ("Nutrition Unit".to_string(), 1),
                ("Security".to_string(), 1),
                ("Vents".to_string(), 1),
            ],
            "expected 5/7 clean pairs on right scroll (Rest Space 02 and Shooting Range 01 occluded)"
        );
        // Zero false readings: green 39/50 pills never produce a level.
        for (_, lvl) in lpairs.iter().chain(rpairs.iter()) {
            assert!((0..=6).contains(lvl));
        }
    }

    #[test]
    fn hideout_overview_robustness_three_pans() {
        use eft_hq::capture::{
            classify_frame, is_hideout_detail_frame, region_hash, CapturedFrame, ScreenKind,
        };

        let ov_path = Path::new("tests/capture-fixtures/hideout-overview-2000x1125.png");
        let pan_paths = [
            "tests/capture-fixtures/hideout-overview-pan1-2558x1399.png",
            "tests/capture-fixtures/hideout-overview-pan2-2290x1148.png",
            "tests/capture-fixtures/hideout-overview-pan3-2090x1194.png",
        ];
        if !ov_path.exists() || pan_paths.iter().any(|p| !Path::new(p).exists()) {
            println!("SKIP (overview pan fixtures absent)");
            return;
        }

        let (ow, oh, obgra) = load_png_bgra(ov_path);
        let base = CapturedFrame {
            width: ow,
            height: oh,
            bgra: obgra.clone(),
        };
        assert_eq!(classify_frame(&base), Some(ScreenKind::Hideout));
        assert!(!is_hideout_detail_frame(&base));
        let base_hash = region_hash(&base, ScreenKind::Hideout);

        // 1. Raw cropped pans missing bottom bar / nav bar must NOT classify as Hideout
        //    (proves classifier never keys on 3D icons or their numerals alone).
        let mut pans = Vec::new();
        for p in pan_paths {
            let (pw, ph, pbgra) = load_png_bgra(Path::new(p));
            let pf = CapturedFrame { width: pw, height: ph, bgra: pbgra };
            assert_eq!(
                classify_frame(&pf),
                None,
                "cropped pan {} missing bottom bar/nav must not classify on 3D icons",
                p
            );
            pans.push(pf);
        }

        // 2. Replacing the ENTIRE 3D viewport (y=0.10..0.88) inside the full overview
        //    frame with each pan's 3D scene, pure black (all icons vanished), or pure
        //    mid-gray must keep classification = Hideout and identical region_hash.
        let y0 = (oh as f32 * 0.10).round() as usize;
        let y1 = (oh as f32 * 0.88).round() as usize;
        let paste_pan = |pan: &CapturedFrame| -> CapturedFrame {
            let mut bgra = obgra.clone();
            for y in y0..y1 {
                let sy = ((y - y0) * pan.height as usize) / (y1 - y0).max(1);
                for x in 0..(ow as usize) {
                    let sx = (x * pan.width as usize) / (ow as usize);
                    let si = (sy * pan.width as usize + sx) * 4;
                    let di = (y * ow as usize + x) * 4;
                    bgra[di..di + 4].copy_from_slice(&pan.bgra[si..si + 4]);
                }
            }
            CapturedFrame { width: ow, height: oh, bgra }
        };
        let fill_viewport = |v: u8| -> CapturedFrame {
            let mut bgra = obgra.clone();
            for y in y0..y1 {
                for x in 0..(ow as usize) {
                    let di = (y * ow as usize + x) * 4;
                    bgra[di] = v;
                    bgra[di + 1] = v;
                    bgra[di + 2] = v;
                    bgra[di + 3] = 255;
                }
            }
            CapturedFrame { width: ow, height: oh, bgra }
        };

        let variants = [
            ("pan1", paste_pan(&pans[0])),
            ("pan2", paste_pan(&pans[1])),
            ("pan3", paste_pan(&pans[2])),
            ("black_no_icons", fill_viewport(0)),
            ("gray_no_icons", fill_viewport(128)),
        ];
        for (label, vf) in &variants {
            assert_eq!(
                classify_frame(vf),
                Some(ScreenKind::Hideout),
                "overview variant {} must still classify as Hideout",
                label
            );
            assert!(
                !is_hideout_detail_frame(vf),
                "overview variant {} must not misclassify as detail panel",
                label
            );
            assert_eq!(
                region_hash(vf, ScreenKind::Hideout),
                base_hash,
                "overview variant {} changed region_hash due to 3D viewport icons",
                label
            );
        }
    }

    #[test]
    fn character_real_fixtures_classify_and_extract_level_and_exp_without_wallet() {
        use eft_hq::capture::{
            classify_frame, region_hash, CaptureWorkItem, CapturedFrame, ScreenKind,
        };
        use eft_hq::recognition::{
            process_capture_item_with_all_confirmers, recognize_character_frame,
            HideoutLevelConfirmer, QuestNameConfirmer, StandingsConfirmer, WalletConfirmer,
        };
        use eft_hq::state::{self, Manual, Wallet};

        // Ensure non-Character full-frame fixtures never misclassify as Character.
        for other in [
            "tests/capture-fixtures/hideout-overview-2000x1125.png",
            "tests/capture-fixtures/hideout-detail-intel-center-full-2558x1439.png",
            "tests/capture-fixtures/trading-full-2560x1440.png",
        ] {
            let p = Path::new(other);
            if p.exists() {
                let (w, h, bgra) = load_png_bgra(p);
                let frame = CapturedFrame { width: w, height: h, bgra };
                assert_ne!(
                    classify_frame(&frame),
                    Some(ScreenKind::Character),
                    "{} must not misclassify as Character",
                    other
                );
            }
        }

        let ov_path = Path::new("tests/capture-fixtures/character-overall-2000x1123.png");
        let sk_path = Path::new("tests/capture-fixtures/character-skills-2000x1124.png");
        if !ov_path.exists() || !sk_path.exists() {
            println!("SKIP (character fixtures absent)");
            return;
        }

        // 1. OVERALL tab: level 21, EXP 511,710
        let (ow, oh, obgra) = load_png_bgra(ov_path);
        let oframe = CapturedFrame { width: ow, height: oh, bgra: obgra.clone() };
        assert_eq!(classify_frame(&oframe), Some(ScreenKind::Character));
        let ov = recognize_character_frame(ow, oh, &obgra)
            .unwrap_or_else(|e| panic!("character OVERALL failed: {}", e));
        println!("REAL CHARACTER OVERALL READ: {:?}", ov);
        assert_eq!(ov.tab.as_deref(), Some("OVERALL"));
        assert_eq!(ov.level, 21);
        assert_eq!(ov.exp, Some(511_710));

        // 2. SKILLS tab: level 21 (NOT next level 22), current EXP 511,710, remaining 66,268
        let (sw, sh, sbgra) = load_png_bgra(sk_path);
        let sframe = CapturedFrame { width: sw, height: sh, bgra: sbgra.clone() };
        assert_eq!(classify_frame(&sframe), Some(ScreenKind::Character));
        let sk = recognize_character_frame(sw, sh, &sbgra)
            .unwrap_or_else(|e| panic!("character SKILLS failed: {}", e));
        println!("REAL CHARACTER SKILLS READ: {:?}", sk);
        assert_eq!(sk.tab.as_deref(), Some("SKILLS"));
        assert_eq!(sk.level, 21, "must record current level 21, NEVER next level 22");
        assert_eq!(sk.exp, Some(511_710));
        assert_eq!(sk.remaining, Some(66_268));

        // Region hash differs between OVERALL and SKILLS tabs.
        assert_ne!(
            region_hash(&oframe, ScreenKind::Character),
            region_hash(&sframe, ScreenKind::Character)
        );

        // Full capture pipeline updates manual.level_captured ONLY (never wallet/traders).
        let dir = std::env::temp_dir().join(format!("eft-hq-character-real-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut seed = Manual::default();
        seed.wallet = Some(Wallet {
            rub: 5_117_600,
            eur: 6_960,
            usd: 2_254,
            captured_utc: Some("2026-12-29T18:44:28Z".into()),
        });
        state::save_manual(&dir, &seed).unwrap();

        let mut wc = WalletConfirmer::new();
        let mut sconf = StandingsConfirmer::new();
        let mut qc = QuestNameConfirmer::new();
        let mut hc = HideoutLevelConfirmer::new();
        let item = CaptureWorkItem {
            screen: ScreenKind::Character,
            frame: sframe.clone(),
            region_hash: region_hash(&sframe, ScreenKind::Character),
            captured_utc: "2026-12-29T23:50:00Z".into(),
        };
        // v2.10: a changed level needs two agreeing reads — the first frame is
        // held, the identical second frame confirms and writes.
        let out1 = process_capture_item_with_all_confirmers(&dir, &item, &mut wc, &mut qc, &mut hc, &mut sconf);
        assert!(!out1.accepted && !out1.updated);
        let out = process_capture_item_with_all_confirmers(&dir, &item, &mut wc, &mut qc, &mut hc, &mut sconf);
        assert!(out.accepted && out.updated);
        assert_eq!(out.level, Some(21));

        let after = state::load_manual(&dir);
        assert_eq!(after.level_captured.as_ref().map(|c| c.value), Some(21));
        assert_eq!(after.wallet, seed.wallet, "CHARACTER read must never modify wallet");
        assert!(after.trader_state.is_empty());

        let log = std::fs::read_to_string(dir.join("capture.log")).unwrap();
        assert!(log.contains("CHARACTER ACCEPTED tab=SKILLS level=21 exp=511710 remaining=66268 changed=true"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Cross-platform v2.2.2 mosaic integration fixtures (do not require gitignored PNGs).
mod mosaic_v222_tests {
    use eft_hq::capture::ScreenKind;
    use eft_hq::recognition::{
        apply_character_wallet_read_to_dir, apply_single_trader_read_to_dir,
        apply_stash_partial_read_to_dir_with_ocr, apply_trading_read_to_dir, ParsedTrading,
        PartialWallet, StandingsConfirmer, TraderReading, WalletConfirmer, TRADERS,
        WALLET_SUSPECTED_TRUNCATION_REASON,
    };
    use eft_hq::state::{self, Manual, TraderState, Wallet};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "eft-hq-mosaic-{}-{}-{}",
            label,
            std::process::id(),
            id
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn seed_all_nine_traders_and_wallet(dir: &std::path::Path) {
        let mut manual = Manual::default();
        for (i, &name) in TRADERS.iter().enumerate() {
            manual.trader_state.insert(
                name.to_string(),
                TraderState {
                    ll: Some(2),
                    rep: Some(0.20 + i as f64 * 0.05),
                    captured_utc: Some("2026-12-29T18:00:00Z".into()),
                },
            );
        }
        manual.wallet = Some(Wallet {
            rub: 5_117_600,
            eur: 6_960,
            usd: 2_254,
            captured_utc: Some("2026-12-29T18:44:28Z".into()),
        });
        state::save_manual(dir, &manual).unwrap();
    }

    #[test]
    fn mosaic_three_of_nine_with_clean_wallet_writes_wallet_and_three_traders_only() {
        let dir = temp_dir("3of9-clean-wallet");
        seed_all_nine_traders_and_wallet(&dir);

        let parsed = ParsedTrading {
            traders: vec![
                TraderReading { trader: "Prapor".into(), ll: Some(2), rep: Some(0.90), locked: false },
                TraderReading { trader: "Therapist".into(), ll: Some(2), rep: Some(0.80), locked: false },
                TraderReading { trader: "Skier".into(), ll: Some(1), rep: Some(0.35), locked: false },
            ],
            wallet: Some(Wallet {
                rub: 5_250_000,
                eur: 7_000,
                usd: 2_300,
                captured_utc: None,
            }),
            wallet_raw_ocr: Some("P 5 250 000 e 7 000 s 2 300".into()),
            level: None,
            reps_count: 3,
            lls_count: 3,
        };

        let mut wc = WalletConfirmer::new();
        let mut sconf = StandingsConfirmer::new();
        // Read 1 writes nothing: wallet AND the 3 changed standings all await
        // two-read confirmation (v2.10).
        let r1 = apply_trading_read_to_dir(&dir, &parsed, "2026-12-29T20:23:15Z", &mut wc, &mut sconf);
        assert!(r1.accepted && !r1.updated && r1.wallet_unconfirmed);
        let m1 = state::load_manual(&dir);
        assert_eq!(m1.wallet.as_ref().map(|w| (w.rub, w.eur, w.usd)), Some((5_117_600, 6_960, 2_254)));
        assert_eq!(m1.wallet.as_ref().and_then(|w| w.captured_utc.as_deref()), Some("2026-12-29T18:44:28Z"));
        assert_eq!(m1.trader_state.get("Prapor").unwrap().rep, Some(0.20));
        assert_eq!(m1.trader_state.get("Prapor").unwrap().captured_utc.as_deref(), Some("2026-12-29T18:00:00Z"));
        assert_eq!(m1.trader_state.get("Therapist").unwrap().rep, Some(0.25));
        assert_eq!(m1.trader_state.get("Skier").unwrap().rep, Some(0.20 + 3.0 * 0.05));

        // Read 2 confirms wallet and standings together, leaving the 6
        // unparsed traders untouched.
        let r2 = apply_trading_read_to_dir(&dir, &parsed, "2026-12-29T20:23:17Z", &mut wc, &mut sconf);
        assert!(r2.accepted && r2.updated && !r2.wallet_unconfirmed);
        let m2b = state::load_manual(&dir);
        assert_eq!(m2b.trader_state.get("Prapor").unwrap().rep, Some(0.90));
        assert_eq!(m2b.trader_state.get("Therapist").unwrap().rep, Some(0.80));
        assert_eq!(m2b.trader_state.get("Skier").unwrap().rep, Some(0.35));
        let m2 = state::load_manual(&dir);
        assert_eq!(m2.wallet.as_ref().map(|w| (w.rub, w.eur, w.usd)), Some((5_250_000, 7_000, 2_300)));
        assert_eq!(m2.wallet.as_ref().and_then(|w| w.captured_utc.as_deref()), Some("2026-12-29T20:23:17Z"));

        for (i, &name) in TRADERS.iter().enumerate() {
            let ts = m2.trader_state.get(name).unwrap();
            if matches!(name, "Prapor" | "Therapist" | "Skier") {
                assert_eq!(ts.captured_utc.as_deref(), Some("2026-12-29T20:23:17Z"));
            } else {
                assert_eq!(ts.rep, Some(0.20 + i as f64 * 0.05));
                assert_eq!(ts.captured_utc.as_deref(), Some("2026-12-29T18:00:00Z"));
            }
        }

        let log = std::fs::read_to_string(dir.join("capture.log")).unwrap();
        assert!(log.contains("TRADING ACCEPTED reps=3/9"));
        assert!(log.contains("standings_changed=true"));
        assert!(log.contains("wallet_changed=true"));
        assert!(!log.contains("minimum 7 required"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mosaic_nine_of_nine_with_corrupt_wallet_writes_standings_only() {
        let dir = temp_dir("9of9-corrupt-wallet");
        seed_all_nine_traders_and_wallet(&dir);

        let parsed = ParsedTrading {
            traders: TRADERS
                .iter()
                .enumerate()
                .map(|(i, &name)| TraderReading {
                    trader: name.to_string(),
                    ll: Some(3),
                    rep: Some(0.50 + i as f64 * 0.05),
                    locked: false,
                })
                .collect(),
            // Truncated RUB (5_117) and EUR (6) plus truncated USD (2) must all be rejected.
            wallet: Some(Wallet { rub: 5_117, eur: 6, usd: 2, captured_utc: None }),
            wallet_raw_ocr: Some("P 5 117 e 6 s 2".into()),
            level: None,
            reps_count: 9,
            lls_count: 9,
        };

        let mut wc = WalletConfirmer::new();
        let mut sconf = StandingsConfirmer::new();
        for ts in ["2026-12-29T20:24:00Z", "2026-12-29T20:24:02Z"] {
            let out = apply_trading_read_to_dir(&dir, &parsed, ts, &mut wc, &mut sconf);
            assert!(out.accepted);
            assert!(!out.wallet_unconfirmed);
            assert_eq!(out.reason.as_deref(), Some(WALLET_SUSPECTED_TRUNCATION_REASON));
        }

        let m = state::load_manual(&dir);
        // Wallet completely untouched.
        assert_eq!(m.wallet.as_ref().map(|w| (w.rub, w.eur, w.usd)), Some((5_117_600, 6_960, 2_254)));
        assert_eq!(m.wallet.as_ref().and_then(|w| w.captured_utc.as_deref()), Some("2026-12-29T18:44:28Z"));
        // All 9 standings updated on the confirming frame (v2.10 two-read rule).
        for (i, &name) in TRADERS.iter().enumerate() {
            let ts = m.trader_state.get(name).unwrap();
            assert_eq!(ts.ll, Some(3));
            assert_eq!(ts.rep, Some(0.50 + i as f64 * 0.05));
            assert_eq!(ts.captured_utc.as_deref(), Some("2026-12-29T20:24:02Z"));
        }

        let log = std::fs::read_to_string(dir.join("capture.log")).unwrap();
        assert!(log.contains("TRADING ACCEPTED reps=9/9"));
        assert!(log.contains("standings_changed=true wallet_changed=false"));
        assert!(log.contains("suspected truncation"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mosaic_single_trader_screen_updates_only_that_trader() {
        let dir = temp_dir("single-trader");
        seed_all_nine_traders_and_wallet(&dir);

        let reading = TraderReading {
            trader: "Therapist".into(),
            ll: Some(3),
            rep: Some(0.80),
            locked: false,
        };
        let mut wc = WalletConfirmer::new();
        let mut sconf = StandingsConfirmer::new();
        // v2.10: a changed standing lands only on the second agreeing read.
        let out1 = apply_single_trader_read_to_dir(
            &dir,
            &reading,
            None,
            None,
            None,
            "2026-12-29T20:25:00Z",
            &mut wc, &mut sconf);
        assert!(out1.accepted && !out1.updated);
        let out = apply_single_trader_read_to_dir(
            &dir,
            &reading,
            None,
            None,
            None,
            "2026-12-29T20:25:02Z",
            &mut wc, &mut sconf);
        assert!(out.accepted && out.updated);

        let m = state::load_manual(&dir);
        let th = m.trader_state.get("Therapist").unwrap();
        assert_eq!(th.ll, Some(3));
        assert_eq!(th.rep, Some(0.80));
        assert_eq!(th.captured_utc.as_deref(), Some("2026-12-29T20:25:02Z"));

        // Every other trader and wallet stays untouched with original timestamps.
        for (i, &name) in TRADERS.iter().enumerate() {
            if name == "Therapist" {
                continue;
            }
            let ts = m.trader_state.get(name).unwrap();
            assert_eq!(ts.ll, Some(2));
            assert_eq!(ts.rep, Some(0.20 + i as f64 * 0.05));
            assert_eq!(ts.captured_utc.as_deref(), Some("2026-12-29T18:00:00Z"));
        }
        assert_eq!(m.wallet.as_ref().and_then(|w| w.captured_utc.as_deref()), Some("2026-12-29T18:44:28Z"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mosaic_character_screen_wallet_updates_with_zero_traders() {
        let dir = temp_dir("character-wallet");
        // Start with existing wallet and ZERO trader entries.
        let mut manual = Manual::default();
        manual.wallet = Some(Wallet {
            rub: 5_117_600,
            eur: 6_960,
            usd: 2_254,
            captured_utc: Some("2026-12-29T18:44:28Z".into()),
        });
        state::save_manual(&dir, &manual).unwrap();

        let partial = PartialWallet {
            rub: Some(5_400_000),
            eur: Some(6_960),
            usd: Some(2_400),
        };
        let mut wc = WalletConfirmer::new();
        let mut sconf = StandingsConfirmer::new();
        let o1 = apply_character_wallet_read_to_dir(
            &dir,
            &partial,
            Some("P 5 400 000 e 6 960 s 2 400"),
            "2026-12-29T20:26:00Z",
            &mut wc,
        );
        assert!(!o1.accepted && o1.wallet_unconfirmed && !o1.updated);
        assert_eq!(o1.screen, ScreenKind::Character);

        let o2 = apply_character_wallet_read_to_dir(
            &dir,
            &partial,
            Some("P 5 400 000 e 6 960 s 2 400"),
            "2026-12-29T20:26:02Z",
            &mut wc,
        );
        assert!(o2.accepted && o2.updated && !o2.wallet_unconfirmed);
        let m = state::load_manual(&dir);
        assert!(m.trader_state.is_empty());
        assert_eq!(m.wallet.as_ref().map(|w| (w.rub, w.eur, w.usd)), Some((5_400_000, 6_960, 2_400)));
        assert_eq!(m.wallet.as_ref().and_then(|w| w.captured_utc.as_deref()), Some("2026-12-29T20:26:02Z"));

        let log = std::fs::read_to_string(dir.join("capture.log")).unwrap();
        assert!(log.contains("CHARACTER ACCEPTED"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mosaic_zero_of_nine_with_clean_wallet_and_stash_still_update_independently() {
        let dir = temp_dir("0of9-clean-wallet");
        seed_all_nine_traders_and_wallet(&dir);

        let zero_reps = ParsedTrading {
            traders: Vec::new(),
            wallet: Some(Wallet {
                rub: 5_300_000,
                eur: 6_960,
                usd: 2_254,
                captured_utc: None,
            }),
            wallet_raw_ocr: Some("P 5 300 000 e 6 960 s 2 254".into()),
            level: None,
            reps_count: 0,
            lls_count: 0,
        };
        let mut wc = WalletConfirmer::new();
        let mut sconf = StandingsConfirmer::new();
        let r1 = apply_trading_read_to_dir(&dir, &zero_reps, "2026-12-29T20:27:00Z", &mut wc, &mut sconf);
        assert!(!r1.accepted && r1.wallet_unconfirmed && !r1.updated);
        let r2 = apply_trading_read_to_dir(&dir, &zero_reps, "2026-12-29T20:27:02Z", &mut wc, &mut sconf);
        assert!(r2.accepted && r2.updated && !r2.wallet_unconfirmed);

        let m = state::load_manual(&dir);
        assert_eq!(m.wallet.as_ref().map(|w| w.rub), Some(5_300_000));
        assert_eq!(m.wallet.as_ref().and_then(|w| w.captured_utc.as_deref()), Some("2026-12-29T20:27:02Z"));
        for &name in &TRADERS {
            assert_eq!(
                m.trader_state.get(name).unwrap().captured_utc.as_deref(),
                Some("2026-12-29T18:00:00Z")
            );
        }

        // Stash screen partial currency update (RUB only) preserves EUR & USD.
        let p_rub = PartialWallet { rub: Some(5_310_000), eur: None, usd: None };
        let _ = apply_stash_partial_read_to_dir_with_ocr(&dir, &p_rub, Some("P 5 310 000"), "2026-12-29T20:27:04Z", &mut wc);
        let s2 = apply_stash_partial_read_to_dir_with_ocr(&dir, &p_rub, Some("P 5 310 000"), "2026-12-29T20:27:06Z", &mut wc);
        assert!(s2.accepted && s2.updated);
        let m2 = state::load_manual(&dir);
        assert_eq!(m2.wallet.as_ref().map(|w| (w.rub, w.eur, w.usd)), Some((5_310_000, 6_960, 2_254)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mosaic_level_updates_independently_of_standings_and_wallet() {
        let dir = temp_dir("level-independent");
        seed_all_nine_traders_and_wallet(&dir);

        let level_only = ParsedTrading {
            traders: Vec::new(),
            wallet: None,
            wallet_raw_ocr: None,
            level: Some(21),
            reps_count: 0,
            lls_count: 0,
        };
        let mut wc = WalletConfirmer::new();
        let mut sconf = StandingsConfirmer::new();
        // v2.10: a changed level lands only on the second agreeing read.
        let out1 = apply_trading_read_to_dir(&dir, &level_only, "2026-12-29T20:28:00Z", &mut wc, &mut sconf);
        assert!(!out1.updated);
        let out = apply_trading_read_to_dir(&dir, &level_only, "2026-12-29T20:28:02Z", &mut wc, &mut sconf);
        assert!(out.accepted && out.updated);
        assert_eq!(out.level, Some(21));

        let m = state::load_manual(&dir);
        assert_eq!(m.level_captured.as_ref().map(|c| c.value), Some(21));
        assert_eq!(m.level_captured.as_ref().and_then(|c| c.captured_utc.as_deref()), Some("2026-12-29T20:28:02Z"));
        assert_eq!(m.wallet.as_ref().and_then(|w| w.captured_utc.as_deref()), Some("2026-12-29T18:44:28Z"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
