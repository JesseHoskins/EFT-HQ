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
}
