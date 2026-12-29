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
            assert!(
                rep_ok >= 7,
                "{}: expected >= 7/9 exact reps, got {}/9",
                fpath,
                rep_ok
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

    fn build_synthetic_hideout_frame(station: &str, level_text: &str) -> (u32, u32, Vec<u8>) {
        let (w, h) = (1920u32, 1080u32);
        let mut bgra = vec![0u8; (w as usize) * (h as usize) * 4];
        // Dim hideout 3D viewport background
        fill_rect_bgra(&mut bgra, w, h, 0, 0, w, h, 36, 34, 30);
        // Dark top chrome and bottom toolbar
        fill_rect_bgra(&mut bgra, w, h, 0, 0, w, 56, 18, 22, 26);
        fill_rect_bgra(&mut bgra, w, h, 0, 972, w, h, 16, 20, 24);
        // Left-side dark-slate station detail panel
        fill_rect_bgra(&mut bgra, w, h, 38, 108, 768, 820, 24, 32, 42);
        fill_rect_bgra(&mut bgra, w, h, 46, 116, 760, 340, 32, 42, 54);
        // Station title inside title_rect (x=0.02..0.42, y=0.10..0.22 => y=108..237)
        draw_text_5x7(&mut bgra, w, h, 76, 152, 5, station, 235, 238, 242);
        // Level text inside level_rect (x=0.02..0.42, y=0.20..0.34 => y=216..367)
        draw_text_5x7(&mut bgra, w, h, 76, 256, 5, level_text, 230, 234, 240);
        (w, h, bgra)
    }

    #[test]
    fn synthetic_hideout_frame_runs_real_winrt_ocr_and_confirms() {
        use eft_hq::capture::{classify_frame, region_hash, CaptureWorkItem, CapturedFrame, ScreenKind};
        use eft_hq::recognition::{
            process_capture_item_with_all_confirmers, recognize_hideout_frame,
            HideoutLevelConfirmer, QuestNameConfirmer, WalletConfirmer,
            HIDEOUT_LEVEL_NOT_CONFIRMED_REASON,
        };
        use eft_hq::state;

        let (hw, hh, hbgra) = build_synthetic_hideout_frame("HEATING", "LEVEL 2");
        let hframe = CapturedFrame { width: hw, height: hh, bgra: hbgra.clone() };
        assert_eq!(classify_frame(&hframe), Some(ScreenKind::Hideout));
        let h_res = recognize_hideout_frame(hw, hh, &hbgra);
        println!("SYNTHETIC HIDEOUT (Heating 2) WinRT OCR result: {:?}", h_res);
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

        let (mw, mh, mbgra) = build_synthetic_hideout_frame("MEDSTATION", "LEVEL 1");
        let mframe = CapturedFrame { width: mw, height: mh, bgra: mbgra.clone() };
        assert_eq!(classify_frame(&mframe), Some(ScreenKind::Hideout));
        let m_res = recognize_hideout_frame(mw, mh, &mbgra);
        println!("SYNTHETIC HIDEOUT (Medstation 1) WinRT OCR result: {:?}", m_res);
        let m_readings = m_res.expect("WinRT OCR should parse synthetic HIDEOUT Medstation frame");
        assert_eq!(m_readings.len(), 1);
        assert_eq!(m_readings[0].station, "Medstation");
        assert_eq!(m_readings[0].level, 1);

        let dir = std::env::temp_dir().join(format!("eft-hq-hideout-fixture-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut wc = WalletConfirmer::new();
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

        let out1 = process_capture_item_with_all_confirmers(&dir, &h_item_1, &mut wc, &mut qc, &mut hc);
        assert!(!out1.accepted && !out1.updated);
        assert_eq!(out1.reason.as_deref(), Some(HIDEOUT_LEVEL_NOT_CONFIRMED_REASON));
        assert!(state::load_manual(&dir).hideout_levels.is_empty());

        let out2 = process_capture_item_with_all_confirmers(&dir, &h_item_2, &mut wc, &mut qc, &mut hc);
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
        let mout1 = process_capture_item_with_all_confirmers(&dir, &m_item_1, &mut wc, &mut qc, &mut hc);
        assert!(!mout1.accepted && !mout1.updated);
        let mout2 = process_capture_item_with_all_confirmers(&dir, &m_item_2, &mut wc, &mut qc, &mut hc);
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
            HideoutLevelConfirmer, QuestNameConfirmer, WalletConfirmer,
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
        let o1 = process_capture_item_with_all_confirmers(&dir, &item1, &mut wc, &mut qc, &mut hc);
        assert!(!o1.accepted && !o1.updated);
        let o2 = process_capture_item_with_all_confirmers(&dir, &item2, &mut wc, &mut qc, &mut hc);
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
}
