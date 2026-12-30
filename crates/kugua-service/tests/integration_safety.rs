#![forbid(unsafe_code)]

use chrono::{Duration, Utc};
use kugua_domain::audit::{AuditJournal, AuditRecord};
use kugua_domain::config::{AppPaths, KuguaGcConfig, WhitelistState};
use kugua_domain::disk::{
    build_cleanup_plan, execute_validated_plan, find_duplicate_files, scan_cleanup_candidates,
    vacuum_sqlite_safely,
};
use kugua_domain::governor::EcoQoSTracker;
use kugua_domain::lineage::{scan_shadow_processes, ProcessLineageGraph};
use kugua_domain::memory::MemorySlimmer;
use kugua_domain::rules::{parse_winapp2_ini_with_trust, RulePack};
use kugua_domain::safety::{SafetyValidator, SafetyViolation};
use kugua_domain::types::{
    CleanupCandidate, CleanupCategory, ExecutionPlan, FileLockHolder, MemoryAreas, MemoryTrimMode,
    PlanAction, ProcessEvent, ProcessInfo, RiskLevel, SignatureStatus, SystemHal,
};
use kugua_ipc::{IpcClient, IpcCommand, IpcResult, IpcServer};
use kugua_service::GovernorRuntime;
use kugua_sys::mock::MockSystemHal;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tempfile::TempDir;

fn sample_proc(pid: u32, ppid: u32, ct: u64, name: &str, cmd: &str, ram_mb: u64) -> ProcessInfo {
    ProcessInfo {
        pid,
        ppid,
        creation_time_100ns: ct,
        name: name.to_string(),
        image_path: format!(r"C:\Tools\{name}"),
        cmdline: cmd.to_string(),
        cpu_percent: 2.0,
        private_working_set_bytes: ram_mb * 1024 * 1024,
        working_set_bytes: (ram_mb + 32) * 1024 * 1024,
        io_read_bytes: 0,
        io_write_bytes: 0,
        vram_bytes: 0,
        priority_class: 0x20,
        eco_qos_enabled: false,
        is_suspended: false,
        has_visible_window: false,
        signature_status: SignatureStatus::Unknown,
        is_elevated: false,
        is_protected: false,
        parent_name: None,
    }
}

#[test]
fn fail_closed_blocks_corrupt_empty_and_unknown_field_configs() {
    let tmp = TempDir::new().unwrap();

    // 1. Corrupted TOML syntax
    let bad_cfg = tmp.path().join("corrupt.toml");
    std::fs::write(&bad_cfg, "this is = [corrupted toml").unwrap();
    let wl = WhitelistState::load_fail_closed(&bad_cfg);
    assert!(!wl.is_healthy());

    // 2. Empty 0-byte truncated config file MUST Fail-Closed!
    let empty_cfg = tmp.path().join("empty.toml");
    std::fs::write(&empty_cfg, "").unwrap();
    let wl_empty = WhitelistState::load_fail_closed(&empty_cfg);
    assert!(
        !wl_empty.is_healthy(),
        "0-byte config must activate Fail-Closed safe mode"
    );

    // 3. Unknown / typo field MUST Fail-Closed via deny_unknown_fields!
    let typo_cfg = tmp.path().join("typo.toml");
    std::fs::write(
        &typo_cfg,
        "schema_version = 1\n[whitelist]\nexcluded_procceses = [\"important.exe\"]\n",
    )
    .unwrap();
    let wl_typo = WhitelistState::load_fail_closed(&typo_cfg);
    assert!(
        !wl_typo.is_healthy(),
        "unknown field typo in whitelist must activate Fail-Closed safe mode"
    );

    let hal = MockSystemHal::with_realistic_sample();
    let validator = SafetyValidator::new(&RulePack::builtin(), HashMap::new());
    let plan = ExecutionPlan {
        plan_id: "test-fail-closed".to_string(),
        created_at: Utc::now(),
        dry_run: false,
        automated: true,
        actions: vec![PlanAction::RecycleFile {
            rule_id: "sys.windows.temp".to_string(),
            path: tmp.path().join("junk.tmp"),
            estimated_bytes: 128,
            risk: RiskLevel::Safe,
        }],
    };
    let err = validator.validate_plan(&plan, &wl, &hal).unwrap_err();
    assert!(matches!(err, SafetyViolation::FailClosedMode(_)));
}

#[test]
fn safety_blocks_traversal_smuggling_vhdx_ancestors_os_dirs_ai_assets_and_reparse_points() {
    let tmp = TempDir::new().unwrap();
    let hal = MockSystemHal::new(true);
    let mut cfg = KuguaGcConfig::default();
    let user_safe_dir = tmp.path().join("my_secret_vault");
    std::fs::create_dir_all(&user_safe_dir).unwrap();
    cfg.whitelist
        .excluded_paths
        .push(user_safe_dir.to_string_lossy().into_owned());
    let wl = WhitelistState::Healthy(cfg);
    let validator = SafetyValidator::new(&RulePack::builtin(), HashMap::new());

    // Traversal & CurDir & Win32 trailing dot/space & NUL & wildcards & UNC
    assert!(matches!(
        validator.validate_cleanup_path(&PathBuf::from(r"C:\Temp\..\Windows\System32"), &wl, &hal),
        Err(SafetyViolation::PathTraversal(_))
    ));
    assert!(matches!(
        validator.validate_cleanup_path(&PathBuf::from(r"C:\."), &wl, &hal),
        Err(SafetyViolation::PathTraversal(_))
    ));
    assert!(validator
        .validate_cleanup_path(&PathBuf::from("C:\\Temp\\foo\0bar"), &wl, &hal)
        .is_err());
    assert!(validator
        .validate_cleanup_path(&PathBuf::from(r"C:\Temp\*.tmp"), &wl, &hal)
        .is_err());
    assert!(validator
        .validate_cleanup_path(&PathBuf::from(r"C:\Windows\System32."), &wl, &hal)
        .is_err());
    assert!(validator
        .validate_cleanup_path(&PathBuf::from(r"\\attacker\share\cache"), &wl, &hal)
        .is_err());

    // Drive root & OS dirs & .vhdx hard block
    assert!(matches!(
        validator.validate_cleanup_path(&PathBuf::from(r"C:\"), &wl, &hal),
        Err(SafetyViolation::RootPathBlocked(_))
    ));
    assert!(matches!(
        validator.validate_cleanup_path(&PathBuf::from(r"C:\Windows\System32\drivers"), &wl, &hal),
        Err(SafetyViolation::ProtectedPath(_))
    ));
    assert!(matches!(
        validator.validate_cleanup_path(&PathBuf::from(r"C:\Users\uuei\ext4.vhdx"), &wl, &hal),
        Err(SafetyViolation::ProtectedPath(_))
    ));

    // AI protected assets (.git, memories, CLAUDE.md)
    assert!(matches!(
        validator.validate_cleanup_path(&PathBuf::from(r"C:\Users\uuei\proj\.git\HEAD"), &wl, &hal),
        Err(SafetyViolation::ProtectedPath(_))
    ));
    assert!(matches!(
        validator.validate_cleanup_path(
            &PathBuf::from(r"C:\Users\uuei\.claude\memories\prefs.md"),
            &wl,
            &hal
        ),
        Err(SafetyViolation::ProtectedPath(_))
    ));
    assert!(matches!(
        validator.validate_cleanup_path(
            &PathBuf::from(r"C:\Users\uuei\.claude\CLAUDE.md"),
            &wl,
            &hal
        ),
        Err(SafetyViolation::ProtectedPath(_))
    ));

    // Ancestor of user-excluded path MUST be blocked (cannot delete parent of excluded dir!)
    assert!(matches!(
        validator.validate_cleanup_path(tmp.path(), &wl, &hal),
        Err(SafetyViolation::ExcludedPath(_))
    ));

    // Leaf AND Ancestor Reparse Point / Junction blocked
    let junction_dir = tmp.path().join("junction_parent");
    std::fs::create_dir_all(&junction_dir).unwrap();
    let child_inside_junction = junction_dir.join("cache.bin");
    std::fs::write(&child_inside_junction, b"hello").unwrap();
    hal.mark_reparse_path(junction_dir.clone());
    assert!(matches!(
        validator.validate_cleanup_path(&child_inside_junction, &wl, &hal),
        Err(SafetyViolation::ReparsePointBlocked(_))
    ));

    // Normal temp cache file allowed
    let ok_cache = tmp.path().join("safe_sub").join("cache.bin");
    std::fs::create_dir_all(ok_cache.parent().unwrap()).unwrap();
    std::fs::write(&ok_cache, b"ok").unwrap();
    assert!(validator
        .validate_cleanup_path(&ok_cache, &wl, &hal)
        .is_ok());

    // `build_cleanup_plan` must also strip WslDocker candidates unconditionally
    let vhdx_cand = CleanupCandidate {
        id: "wsl".to_string(),
        rule_id: "sys.wsl.vhdx".to_string(),
        category: CleanupCategory::WslDocker,
        title_zh: "WSL".to_string(),
        title_en: "WSL".to_string(),
        reason_zh: String::new(),
        reason_en: String::new(),
        path: PathBuf::from(r"C:\Users\uuei\ext4.vhdx"),
        matched_files: Vec::new(),
        estimated_bytes: 1024,
        idle_days: 0,
        risk: RiskLevel::Review,
        selected_by_default: false,
        requires_elevation: false,
        use_recycle_bin: true,
        git_dirty: None,
    };
    let plan = build_cleanup_plan(&[vhdx_cand], false, false, false);
    assert!(plan.actions.is_empty());
}

#[test]
fn selective_winapp2_patterns_and_exclude_key_preserve_parent_and_unmatched_files() {
    let tmp = TempDir::new().unwrap();
    let app_dir = tmp.path().join("DemoApp");
    let cache_dir = app_dir.join("cache");
    std::fs::create_dir_all(&cache_dir).unwrap();
    std::fs::write(app_dir.join("app.exe"), b"bin").unwrap();
    let junk_tmp = cache_dir.join("junk.tmp");
    let keep_log = cache_dir.join("keep.log");
    let user_token = cache_dir.join("token");
    std::fs::write(&junk_tmp, vec![1u8; 4096]).unwrap();
    std::fs::write(&keep_log, vec![2u8; 4096]).unwrap();
    std::fs::write(&user_token, b"secret-hf-token").unwrap();

    let ini = format!(
        "[Selective Cache *]\nSection=Applications\nDefault=True\nDetectFile={}\nFileKey1={}|*.tmp;*.log\nExcludeKey1=FILE|{}|keep.log\n",
        app_dir.join("app.exe").display(),
        cache_dir.display(),
        cache_dir.display()
    );
    let winapp2 = parse_winapp2_ini_with_trust(&ini, true);
    let hal = MockSystemHal::new(true);
    hal.set_trash_dir(tmp.path().join("trash"));
    let wl = WhitelistState::Healthy(KuguaGcConfig::default());
    let empty_pack = RulePack {
        schema_version: 1,
        disk_rules: Vec::new(),
        shadow_signatures: Vec::new(),
        protected_processes: Default::default(),
        protected_assets: Default::default(),
    };
    let validator = SafetyValidator::new(&empty_pack, HashMap::new());
    let candidates = scan_cleanup_candidates(
        &empty_pack,
        &winapp2,
        &wl,
        &validator,
        &hal,
        &HashMap::new(),
    );
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].matched_files, vec![junk_tmp.clone()]);

    let plan = build_cleanup_plan(&candidates, false, false, false);
    let validated = validator.validate_plan(&plan, &wl, &hal).unwrap();
    let audit = AuditJournal::new(tmp.path().join("ops.jsonl"), 1024 * 1024);
    let rep = execute_validated_plan(&validated, &hal, &audit);
    assert_eq!(rep.succeeded, 1);
    assert!(!junk_tmp.exists(), "matched .tmp must be recycled");
    assert!(keep_log.exists(), "ExcludeKey keep.log MUST survive");
    assert!(user_token.exists(), "unmatched token file MUST survive");
    assert!(cache_dir.exists(), "parent cache directory MUST survive");
}

#[test]
fn pid_reuse_and_spoofed_process_name_are_blocked() {
    let hal = MockSystemHal::new(true);
    let old_proc = sample_proc(7777, 100, 10_000, "node.exe", "node mcp-server", 300);
    let stale_identity = old_proc.identity();
    hal.insert_process(old_proc);

    // Simulate OS killing PID 7777 and immediately reusing PID 7777 for a brand-new benign process
    hal.remove_process(7777);
    let reused_proc = sample_proc(
        7777,
        100,
        99_999,
        "notepad.exe",
        "notepad.exe notes.txt",
        20,
    );
    hal.insert_process(reused_proc);

    let wl = WhitelistState::Healthy(KuguaGcConfig::default());
    let validator = SafetyValidator::new(&RulePack::builtin(), HashMap::new());
    let err = validator
        .validate_process_action(&stale_identity, "node.exe", &wl, &hal, false)
        .unwrap_err();
    assert!(matches!(
        err,
        SafetyViolation::PidReuseDetected { pid: 7777 }
    ));

    // Spoofed `process_name` targeting live `lsass.exe` MUST still be rejected via live image_path!
    let lsass = sample_proc(612, 4, 5, "lsass.exe", "", 40);
    let lsass_id = lsass.identity();
    hal.insert_process(lsass);
    assert!(matches!(
        validator.validate_process_action(&lsass_id, "notepad.exe", &wl, &hal, false),
        Err(SafetyViolation::ProtectedProcess(_))
    ));
}

#[test]
fn lineage_graph_detects_orphaned_ai_mcp_shadow_even_after_parent_pid_reused() {
    let now = Utc::now();
    let t_start = now - Duration::hours(3);
    let t_exit = now - Duration::hours(2);

    let mut graph = ProcessLineageGraph::new();
    graph.ingest_event(ProcessEvent::Started {
        pid: 3000,
        ppid: 1000,
        creation_time_100ns: 1000,
        name: "Cursor.exe".to_string(),
        image_path: r"C:\Apps\Cursor.exe".to_string(),
        cmdline: "Cursor.exe".to_string(),
        timestamp: t_start,
    });
    let mut mcp_child = sample_proc(
        4500,
        3000,
        1500,
        "node.exe",
        "node @modelcontextprotocol/server-filesystem --stdio",
        640,
    );
    mcp_child.cpu_percent = 52.0;
    graph.ingest_event(ProcessEvent::Started {
        pid: 4500,
        ppid: 3000,
        creation_time_100ns: 1500,
        name: "node.exe".to_string(),
        image_path: mcp_child.image_path.clone(),
        cmdline: mcp_child.cmdline.clone(),
        timestamp: t_start + Duration::seconds(5),
    });
    graph.ingest_event(ProcessEvent::Exited {
        pid: 3000,
        creation_time_100ns: 1000,
        timestamp: t_exit,
    });
    let recycled_parent = sample_proc(3000, 1000, 99_999, "calc.exe", "calc.exe", 15);
    graph.ingest_event(ProcessEvent::Started {
        pid: 3000,
        ppid: 1000,
        creation_time_100ns: 99_999,
        name: "calc.exe".to_string(),
        image_path: recycled_parent.image_path.clone(),
        cmdline: recycled_parent.cmdline.clone(),
        timestamp: now - Duration::minutes(10),
    });

    let rules = RulePack::builtin();
    let cfg = KuguaGcConfig::default();
    let validator = SafetyValidator::new(&rules, HashMap::new());
    let excluded = cfg.whitelist.normalized_process_set();

    let findings = scan_shadow_processes(
        &[mcp_child, recycled_parent],
        &graph,
        &rules.shadow_signatures,
        &cfg.governor,
        &validator,
        &excluded,
        now,
    );

    assert_eq!(findings.len(), 1);
    let f = &findings[0];
    assert_eq!(f.identity.pid, 4500);
    assert_eq!(f.orphan_parent_name.as_deref(), Some("Cursor.exe"));
    assert!(f.score >= 85, "expected high shadow score, got {}", f.score);
    assert_eq!(f.grace_remaining_secs, 0);
    assert!(f.reason_zh.contains("Cursor.exe"));
}

#[test]
fn eco_qos_restores_exact_state_and_freeze_is_idempotent_and_foreground_safe() {
    let hal = MockSystemHal::new(true);
    let mut fg_proc = sample_proc(2000, 100, 100, "Cursor.exe", "Cursor.exe", 800);
    fg_proc.priority_class = 0x80; // HIGH_PRIORITY_CLASS
    fg_proc.has_visible_window = true;
    let mut bg_proc = sample_proc(2001, 100, 101, "slack.exe", "slack.exe", 500);
    bg_proc.priority_class = 0x20; // NORMAL_PRIORITY_CLASS
                                   // Pre-existing EcoQoS process (e.g., Chrome Efficiency Mode)
    let mut pre_eco = sample_proc(2002, 100, 102, "edge.exe", "edge.exe", 300);
    pre_eco.priority_class = 0x4000; // BELOW_NORMAL_PRIORITY_CLASS
    pre_eco.eco_qos_enabled = true;

    hal.insert_process(fg_proc.clone());
    hal.insert_process(bg_proc.clone());
    hal.insert_process(pre_eco.clone());
    hal.set_foreground_pid(Some(2000));

    let wl = WhitelistState::Healthy(KuguaGcConfig::default());
    let validator = SafetyValidator::new(&RulePack::builtin(), HashMap::new());
    let mut tracker = EcoQoSTracker::new();

    let (throttled, restored) = tracker
        .reconcile_background_eco_qos(
            &[fg_proc.clone(), bg_proc.clone(), pre_eco.clone()],
            Some(2000),
            &wl,
            &validator,
            &hal,
            Utc::now(),
        )
        .unwrap();
    assert_eq!(throttled, 2);
    assert_eq!(restored, 0);
    assert!(!hal.get_process(2000).unwrap().eco_qos_enabled);
    assert!(hal.get_process(2001).unwrap().eco_qos_enabled);
    assert_eq!(hal.get_process(2001).unwrap().priority_class, 0x40);

    // Verify EcoQoSOriginalState exact restoration on restore_all
    let total_restored = tracker.restore_all(&wl, &validator, &hal).unwrap();
    assert_eq!(total_restored, 2);
    assert_eq!(hal.get_process(2001).unwrap().priority_class, 0x20);
    assert!(!hal.get_process(2001).unwrap().eco_qos_enabled);
    // Pre-existing EcoQoS app restores exact BELOW_NORMAL + eco_qos_enabled = true!
    assert_eq!(hal.get_process(2002).unwrap().priority_class, 0x4000);
    assert!(hal.get_process(2002).unwrap().eco_qos_enabled);

    // Freeze foreground process MUST be refused!
    assert!(tracker
        .freeze_process(
            &fg_proc.identity(),
            &fg_proc.name,
            true,
            Some(2000),
            &wl,
            &validator,
            &hal
        )
        .is_err());

    // Double-freeze of background process MUST be idempotent (only 1 suspend call!)
    tracker
        .freeze_process(
            &bg_proc.identity(),
            &bg_proc.name,
            false,
            Some(2000),
            &wl,
            &validator,
            &hal,
        )
        .unwrap();
    tracker
        .freeze_process(
            &bg_proc.identity(),
            &bg_proc.name,
            false,
            Some(2000),
            &wl,
            &validator,
            &hal,
        )
        .unwrap();
    assert!(hal.get_process(2001).unwrap().is_suspended);
    // Single thaw must resume cleanly!
    tracker
        .thaw_process(&bg_proc.identity(), &bg_proc.name, &wl, &validator, &hal)
        .unwrap();
    assert!(!hal.get_process(2001).unwrap().is_suspended);
}

#[test]
fn gentle_memory_slimmer_never_global_empties_working_sets_and_respects_cooldown() {
    // Gentle mode MUST NEVER call global MemoryEmptyWorkingSets!
    let gentle = MemoryAreas::gentle();
    assert!(!gentle.working_sets);
    assert!(gentle.low_priority_standby);

    let hal = MockSystemHal::new(true);
    let fg = sample_proc(1111, 1, 10, "game.exe", "", 2048);
    let bg = sample_proc(2222, 1, 11, "chrome.exe", "", 1024);
    hal.insert_process(fg.clone());
    hal.insert_process(bg.clone());
    hal.set_foreground_pid(Some(1111));
    hal.set_memory_load(90);

    let wl = WhitelistState::Healthy(KuguaGcConfig::default());
    let validator = SafetyValidator::new(&RulePack::builtin(), HashMap::new());
    let mut slimmer = MemorySlimmer::new();
    let graph = ProcessLineageGraph::new();
    let now = Utc::now();

    let snap = hal.query_memory().unwrap();
    assert!(slimmer.can_auto_trim(&wl.config().memory, &snap, now));

    let rep = slimmer
        .execute_trim(
            &kugua_domain::memory::TrimRequest {
                mode: MemoryTrimMode::Gentle,
                automated: false,
                dry_run: false,
                procs: &[fg, bg],
                graph: &graph,
                whitelist: &wl,
                validator: &validator,
                foreground_pid: Some(1111),
                now,
            },
            &hal,
        )
        .unwrap();
    assert_eq!(rep.trimmed_processes, 1); // only bg trimmed; fg protected!
    assert!(rep.reclaimed_bytes > 0);
    assert!(!slimmer.can_auto_trim(&wl.config().memory, &snap, now + Duration::seconds(10)));
    assert!(slimmer.can_auto_trim(&wl.config().memory, &snap, now + Duration::seconds(200)));
}

#[test]
fn duplicate_finder_sqlite_vacuum_and_corrupt_utf8_audit_recovery() {
    let tmp = TempDir::new().unwrap();
    let payload = vec![0x42u8; 32 * 1024];
    let f1 = tmp.path().join("dup_a.bin");
    let f2 = tmp.path().join("dup_b.bin");
    let f3 = tmp.path().join("unique.bin");
    std::fs::write(&f1, &payload).unwrap();
    std::fs::write(&f2, &payload).unwrap();
    std::fs::write(&f3, vec![0x99u8; 32 * 1024]).unwrap();

    let dups = find_duplicate_files(tmp.path(), 1024);
    assert_eq!(dups.len(), 1);
    assert_eq!(dups[0].paths.len(), 2);
    assert_eq!(dups[0].wasted_bytes, 32 * 1024);

    // SQLite VACUUM test
    let db_path = tmp.path().join("app_cache.sqlite");
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute("CREATE TABLE blob (id INTEGER PRIMARY KEY, data BLOB)", [])
            .unwrap();
        let big = vec![7u8; 4096];
        for i in 0..80 {
            conn.execute("INSERT INTO blob VALUES (?1, ?2)", (i, &big))
                .unwrap();
        }
        conn.execute("DELETE FROM blob", []).unwrap();
    }
    let hal = MockSystemHal::new(true);
    let saved = vacuum_sqlite_safely(&db_path, &hal).unwrap();
    assert!(
        saved > 100_000,
        "expected VACUUM to reclaim >100KB, got {saved}"
    );

    // Locked SQLite file must be safely skipped
    hal.set_file_locks(
        db_path.clone(),
        vec![FileLockHolder {
            pid: 9001,
            process_name: "Cursor.exe".to_string(),
            service_short_name: None,
            app_type: "MainWindow".to_string(),
            restartable: true,
        }],
    );
    assert!(vacuum_sqlite_safely(&db_path, &hal).is_err());

    // AuditJournal: append 1 valid record, inject corrupt non-UTF-8 bytes mid-file, append another!
    let log_path = tmp.path().join("operations.jsonl");
    let audit = AuditJournal::new(log_path.clone(), 1024 * 1024);
    audit
        .append(&AuditRecord {
            timestamp: Utc::now(),
            plan_id: "p1".to_string(),
            action: "first".to_string(),
            rule_id: None,
            target: "a".to_string(),
            dry_run: false,
            success: true,
            bytes_reclaimed: 10,
            restore_hint: None,
            error: None,
        })
        .unwrap();
    {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&log_path)
            .unwrap();
        f.write_all(&[0xFF, 0xFE, 0x00, b'\n']).unwrap();
    }
    audit
        .append(&AuditRecord {
            timestamp: Utc::now(),
            plan_id: "p2".to_string(),
            action: "second".to_string(),
            rule_id: None,
            target: "b".to_string(),
            dry_run: false,
            success: true,
            bytes_reclaimed: 20,
            restore_hint: None,
            error: None,
        })
        .unwrap();
    let recovered = audit.read_recent(10).unwrap();
    assert_eq!(recovered.len(), 2);
    assert_eq!(recovered[0].action, "second");
    assert_eq!(recovered[1].action, "first");
}

#[test]
fn session0_service_mode_fails_safe_until_ui_heartbeat_and_enforces_ipc_guards() {
    let tmp = TempDir::new().unwrap();
    let paths = AppPaths {
        config_file: tmp.path().join("kugua-gc.toml"),
        audit_log_file: tmp.path().join("operations.jsonl"),
        data_dir: tmp.path().to_path_buf(),
        is_portable: false,
    };
    let hal = Arc::new(MockSystemHal::new(true));
    let fg = sample_proc(5001, 1, 100, "game.exe", "game.exe", 1024);
    let bg = sample_proc(5002, 1, 101, "slack.exe", "slack.exe", 512);
    hal.insert_process(fg);
    hal.insert_process(bg);
    hal.set_foreground_pid(None); // Simulates Windows Session 0 where GetForegroundWindow returns NULL!

    let runtime = GovernorRuntime::new(hal.clone(), paths, true);

    // Without a UI heartbeat in Service Mode, background_tick MUST NOT throttle anything!
    runtime.background_tick();
    assert!(!hal.get_process(5001).unwrap().eco_qos_enabled);
    assert!(!hal.get_process(5002).unwrap().eco_qos_enabled);

    // Once Session 1+ tray/GUI reports foreground PID 5001, tick throttles ONLY 5002!
    let ack = runtime.handle_command(IpcCommand::ReportUiContext {
        foreground_pid: Some(5001),
        visible_pids: vec![5001],
    });
    assert!(matches!(ack, IpcResult::Ack { .. }));
    runtime.background_tick();
    assert!(!hal.get_process(5001).unwrap().eco_qos_enabled);
    assert!(hal.get_process(5002).unwrap().eco_qos_enabled);

    // Manual trim works once, then immediate second non-dry-run trim is blocked by 30s cooldown!
    let first = runtime.handle_command(IpcCommand::TrimMemory {
        mode: MemoryTrimMode::Gentle,
        dry_run: false,
    });
    assert!(matches!(first, IpcResult::MemoryTrim(_)));
    let second = runtime.handle_command(IpcCommand::TrimMemory {
        mode: MemoryTrimMode::Gentle,
        dry_run: false,
    });
    assert!(
        matches!(second, IpcResult::Error { ref code, .. } if code == "COOLDOWN_ACTIVE"),
        "expected COOLDOWN_ACTIVE, got {second:?}"
    );

    // UNC path in ScanDiskTreemap / FindDuplicates / FindFileLocks MUST be rejected!
    let unc_res = runtime.handle_command(IpcCommand::FindFileLocks {
        path: PathBuf::from(r"\\evil.example\share\leak"),
    });
    assert!(matches!(unc_res, IpcResult::Error { ref code, .. } if code == "INVALID_PATH"));

    let restored = runtime.shutdown_and_restore();
    assert_eq!(restored, 1);
    assert!(!hal.get_process(5002).unwrap().eco_qos_enabled);
}

#[test]
fn ipc_client_server_roundtrip_with_governor_runtime() {
    let tmp = TempDir::new().unwrap();
    let pipe_str = if cfg!(target_os = "windows") {
        format!(
            r"\\.\pipe\kugua-gc-test-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        )
    } else {
        tmp.path()
            .join("test_uuei_pipe.sock")
            .to_string_lossy()
            .into_owned()
    };

    let paths = AppPaths {
        config_file: tmp.path().join("kugua-gc.toml"),
        audit_log_file: tmp.path().join("operations.jsonl"),
        data_dir: tmp.path().to_path_buf(),
        is_portable: true,
    };
    let hal = Arc::new(MockSystemHal::with_realistic_sample());
    let runtime = Arc::new(GovernorRuntime::new(hal, paths, false));

    let server = IpcServer::bind(&pipe_str).unwrap();
    let rt_clone = Arc::clone(&runtime);
    let handle = std::thread::spawn(move || {
        for _ in 0..3 {
            server
                .serve_one(|cmd| rt_clone.handle_command(cmd))
                .unwrap();
        }
    });

    let client = IpcClient::new(pipe_str);
    match client.send(IpcCommand::Ping).unwrap() {
        IpcResult::Pong { service_name, .. } => assert_eq!(service_name, "KuguaGCService"),
        other => panic!("unexpected ping result: {other:?}"),
    }
    match client.send(IpcCommand::GetStatus).unwrap() {
        IpcResult::Status(st) => {
            assert_eq!(st.app_name, "KuguaGC");
            assert_eq!(st.author, "uuei");
            assert!(st.shadow_process_count >= 1);
        }
        other => panic!("unexpected status result: {other:?}"),
    }
    match client.send(IpcCommand::ListProcesses).unwrap() {
        IpcResult::Processes(list) => {
            assert!(!list.is_empty(), "expected non-empty process list over IPC");
        }
        other => panic!("unexpected list processes result: {other:?}"),
    }
    handle.join().unwrap();
}

#[test]
fn r2_canonical_83_default_deny_os_profile_and_repo_ancestor_protection() {
    let tmp = TempDir::new().unwrap();
    let hal = MockSystemHal::new(true);
    let wl = WhitelistState::Healthy(KuguaGcConfig::default());
    let validator = SafetyValidator::new(&RulePack::builtin(), HashMap::new());

    // 1. 8.3 short-name / subst canonical bypass MUST be caught via `hal.canonicalize_final_path`!
    hal.set_canonical_path(
        PathBuf::from(r"C:\PROGRA~1\App\data.bin"),
        PathBuf::from(r"C:\Program Files\App\data.bin"),
    );
    assert!(matches!(
        validator.validate_cleanup_path(&PathBuf::from(r"C:\PROGRA~1\App\data.bin"), &wl, &hal),
        Err(SafetyViolation::ProtectedPath(_))
    ));
    hal.set_canonical_path(
        PathBuf::from(r"C:\Users\uuei\ws\CLAUDE~1.MD"),
        PathBuf::from(r"C:\Users\uuei\ws\CLAUDE.md"),
    );
    assert!(matches!(
        validator.validate_cleanup_path(&PathBuf::from(r"C:\Users\uuei\ws\CLAUDE~1.MD"), &wl, &hal),
        Err(SafetyViolation::ProtectedPath(_))
    ));

    // 2. Default-deny C:\Windows\* & C:\ProgramData\* & KuguaGC data dir & user profile root
    assert!(matches!(
        validator.validate_cleanup_path(
            &PathBuf::from(r"C:\Windows\Servicing\Packages\pkg.cat"),
            &wl,
            &hal
        ),
        Err(SafetyViolation::ProtectedPath(_))
    ));
    assert!(matches!(
        validator.validate_cleanup_path(
            &PathBuf::from(r"C:\ProgramData\KuguaGC\kugua-gc.toml"),
            &wl,
            &hal
        ),
        Err(SafetyViolation::ProtectedPath(_))
    ));
    assert!(matches!(
        validator.validate_cleanup_path(&PathBuf::from(r"C:\Users\alice"), &wl, &hal),
        Err(SafetyViolation::ProtectedPath(_))
    ));

    // 3. Explicitly allowlisted OS cache leaves MUST still pass!
    assert!(validator
        .validate_cleanup_path(
            &PathBuf::from(r"C:\Windows\Temp\old_installer.tmp"),
            &wl,
            &hal
        )
        .is_ok());
    assert!(validator
        .validate_cleanup_path(
            &PathBuf::from(r"C:\ProgramData\Microsoft\Windows\WER\ReportQueue\crash.wer"),
            &wl,
            &hal
        )
        .is_ok());

    // 4. Directory containing `.git` (ancestor wipe prevention) MUST be blocked!
    let repo_dir = tmp.path().join("my_repo");
    std::fs::create_dir_all(repo_dir.join(".git")).unwrap();
    std::fs::write(
        repo_dir.join(".git").join("HEAD"),
        b"ref: refs/heads/main\n",
    )
    .unwrap();
    assert!(matches!(
        validator.validate_cleanup_path(&repo_dir, &wl, &hal),
        Err(SafetyViolation::ProtectedPath(_))
    ));
}

#[test]
fn r2_service_mode_peer_credentials_privilege_separation_and_fail_closed_recovery() {
    use kugua_ipc::PeerCredentials;

    let tmp = TempDir::new().unwrap();
    let paths = AppPaths {
        config_file: tmp.path().join("kugua-gc.toml"),
        audit_log_file: tmp.path().join("operations.jsonl"),
        data_dir: tmp.path().to_path_buf(),
        is_portable: false,
    };
    let hal = Arc::new(MockSystemHal::new(true));
    let mut elev_proc = sample_proc(6001, 1, 100, "svc.exe", "svc.exe --secret supersecret", 100);
    elev_proc.is_elevated = true;
    let user_proc = sample_proc(6002, 1, 101, "app.exe", "app.exe --normal", 50);
    hal.insert_process(elev_proc);
    hal.insert_process(user_proc.clone());

    let runtime = GovernorRuntime::new(hal, paths.clone(), true);
    let low_peer = PeerCredentials {
        pid: 8888,
        is_elevated_admin: false,
    };
    let admin_peer = PeerCredentials {
        pid: 9999,
        is_elevated_admin: true,
    };

    // Medium-IL non-elevated caller can Ping, GetStatus, ReportUiContext, and ListProcesses (redacted!)
    assert!(matches!(
        runtime.handle_command_with_peer(IpcCommand::Ping, low_peer),
        IpcResult::Pong { .. }
    ));
    assert!(matches!(
        runtime.handle_command_with_peer(
            IpcCommand::ReportUiContext {
                foreground_pid: Some(6002),
                visible_pids: vec![6002],
            },
            low_peer
        ),
        IpcResult::Ack { .. }
    ));
    match runtime.handle_command_with_peer(IpcCommand::ListProcesses, low_peer) {
        IpcResult::Processes(list) => {
            let p_elev = list.iter().find(|p| p.pid == 6001).unwrap();
            let p_user = list.iter().find(|p| p.pid == 6002).unwrap();
            assert!(
                p_elev.cmdline.is_empty() && p_user.cmdline.is_empty(),
                "all process cmdlines MUST be redacted for non-elevated Service Mode readers"
            );
        }
        other => panic!("unexpected list result: {other:?}"),
    }
    match runtime.handle_command_with_peer(IpcCommand::ListProcesses, admin_peer) {
        IpcResult::Processes(list) => {
            let p_user = list.iter().find(|p| p.pid == 6002).unwrap();
            assert_eq!(p_user.cmdline, "app.exe --normal");
        }
        other => panic!("unexpected admin list result: {other:?}"),
    }

    // Medium-IL non-elevated caller MUST be blocked from mutations & full-disk scans!
    let mut_cmds = vec![
        IpcCommand::UpdateConfig(KuguaGcConfig::default()),
        IpcCommand::TrimMemory {
            mode: MemoryTrimMode::Gentle,
            dry_run: false,
        },
        IpcCommand::FreezeProcess {
            identity: user_proc.identity(),
            process_name: user_proc.name.clone(),
            trim_after_suspend: true,
        },
        IpcCommand::ScanDiskTreemap {
            root: tmp.path().to_path_buf(),
        },
        IpcCommand::ExecutePlan(ExecutionPlan {
            plan_id: "unpriv-plan".to_string(),
            created_at: Utc::now(),
            dry_run: false,
            automated: false,
            actions: Vec::new(),
        }),
    ];
    for cmd in mut_cmds {
        let res = runtime.handle_command_with_peer(cmd, low_peer);
        assert!(
            matches!(res, IpcResult::Error { ref code, .. } if code == "ELEVATION_REQUIRED"),
            "expected ELEVATION_REQUIRED for non-elevated peer, got {res:?}"
        );
    }

    // Corrupt config -> Fail-Closed -> UpdateConfig MUST be refused, RecoverFromFailClosed MUST restore!
    std::fs::write(&paths.config_file, "broken = [toml").unwrap();
    runtime.reload_config_fail_closed();
    let denied_upd = runtime.handle_command_with_peer(
        IpcCommand::UpdateConfig(KuguaGcConfig::default()),
        admin_peer,
    );
    assert!(
        matches!(denied_upd, IpcResult::Error { ref code, .. } if code == "FAIL_CLOSED_RECOVERY_REQUIRED"),
        "expected FAIL_CLOSED_RECOVERY_REQUIRED on UpdateConfig during Fail-Closed, got {denied_upd:?}"
    );
    let recovered = runtime.handle_command_with_peer(
        IpcCommand::RecoverFromFailClosed(KuguaGcConfig::default()),
        admin_peer,
    );
    assert!(
        matches!(recovered, IpcResult::Config(_)),
        "RecoverFromFailClosed should restore healthy config, got {recovered:?}"
    );
    match runtime.handle_command_with_peer(IpcCommand::GetStatus, admin_peer) {
        IpcResult::Status(st) => assert!(!st.safe_read_only_mode),
        other => panic!("unexpected status after recovery: {other:?}"),
    }
}

#[test]
fn r2_untracked_eco_restore_and_resume_forgery_blocked() {
    use kugua_domain::disk::execute_validated_plan_with_tracker;
    use kugua_domain::types::{EcoQoSAction, EcoQoSOriginalState};
    use std::sync::Mutex;

    let tmp = TempDir::new().unwrap();
    let hal = MockSystemHal::new(true);
    let target = sample_proc(7100, 1, 200, "worker.exe", "worker.exe", 128);
    hal.insert_process(target.clone());

    let wl = WhitelistState::Healthy(KuguaGcConfig::default());
    let validator = SafetyValidator::new(&RulePack::builtin(), HashMap::new());
    let audit = AuditJournal::new(tmp.path().join("ops.jsonl"), 1024 * 1024);
    let tracker = Mutex::new(EcoQoSTracker::new());

    // Forge:
    // 1. REALTIME_PRIORITY_CLASS (0x100) Restore -> blocked at SafetyValidator layer
    // 2. HIGH_PRIORITY_CLASS (0x80) Restore for UNTRACKED PID -> rejected at executor tracker layer
    // 3. ResumeProcess for UNTRACKED PID -> rejected at executor tracker layer
    let plan = ExecutionPlan {
        plan_id: "forged-restore".to_string(),
        created_at: Utc::now(),
        dry_run: false,
        automated: false,
        actions: vec![
            PlanAction::SetEcoQoS {
                identity: target.identity(),
                process_name: target.name.clone(),
                action: EcoQoSAction::Restore(EcoQoSOriginalState {
                    priority_class: 0x100,
                    control_mask: 0,
                    state_mask: 0,
                }),
            },
            PlanAction::SetEcoQoS {
                identity: target.identity(),
                process_name: target.name.clone(),
                action: EcoQoSAction::Restore(EcoQoSOriginalState {
                    priority_class: 0x80,
                    control_mask: 0,
                    state_mask: 0,
                }),
            },
            PlanAction::ResumeProcess {
                identity: target.identity(),
                process_name: target.name.clone(),
            },
        ],
    };
    let validated = validator.validate_plan(&plan, &wl, &hal).unwrap();
    let report =
        execute_validated_plan_with_tracker(&validated, &hal, &audit, Some(&tracker), None);
    assert_eq!(report.succeeded, 0);
    assert_eq!(
        report.blocked + report.failed,
        3,
        "all 3 forged actions must be blocked or rejected: {report:?}"
    );
    assert_eq!(
        hal.get_process(7100).unwrap().priority_class,
        0x20,
        "forged priority_class MUST NEVER be applied to untracked process"
    );
}

#[test]
fn r2_session0_heartbeat_expiry_and_suspended_crash_recovery() {
    let tmp = TempDir::new().unwrap();
    let hal = MockSystemHal::new(true);
    let fg = sample_proc(8001, 1, 10, "ide.exe", "ide.exe", 512);
    let bg_eco = sample_proc(8002, 1, 11, "chat.exe", "chat.exe", 256);
    let bg_frozen = sample_proc(8003, 1, 12, "heavy.exe", "heavy.exe", 1024);
    hal.insert_process(fg.clone());
    hal.insert_process(bg_eco.clone());
    hal.insert_process(bg_frozen.clone());

    let wl = WhitelistState::Healthy(KuguaGcConfig::default());
    let validator = SafetyValidator::new(&RulePack::builtin(), HashMap::new());
    let mut tracker = EcoQoSTracker::new();

    // Throttle background apps and freeze heavy.exe
    tracker
        .reconcile_background_eco_qos(
            &[fg, bg_eco, bg_frozen.clone()],
            Some(8001),
            &wl,
            &validator,
            &hal,
            Utc::now(),
        )
        .unwrap();
    tracker
        .freeze_process(
            &bg_frozen.identity(),
            &bg_frozen.name,
            false,
            Some(8001),
            &wl,
            &validator,
            &hal,
        )
        .unwrap();
    assert!(hal.get_process(8002).unwrap().eco_qos_enabled);
    assert!(hal.get_process(8003).unwrap().is_suspended);

    // Session 0 UI heartbeat expiry: restore_managed_eco_only restores chat.exe WITHOUT thawing heavy.exe
    let restored = tracker
        .restore_managed_eco_only(&wl, &validator, &hal)
        .unwrap();
    assert!(restored >= 1);
    assert!(!hal.get_process(8002).unwrap().eco_qos_enabled);
    assert!(hal.get_process(8003).unwrap().is_suspended);

    // Crash recovery journal: save suspended_recovery.json, simulate restart, verify auto-resume + cleanup
    let recovery_file = tmp.path().join("suspended_recovery.json");
    tracker.save_suspended_recovery(&recovery_file);
    assert!(recovery_file.exists());
    let resumed = EcoQoSTracker::recover_suspended_from_disk(&recovery_file, &hal);
    assert_eq!(resumed, 1);
    assert!(!hal.get_process(8003).unwrap().is_suspended);
    assert!(!recovery_file.exists());
}

#[test]
fn r2_dormant_project_dirty_git_unc_gitdir_and_audit_rotation() {
    use kugua_domain::disk::{compute_project_idle_days, detect_git_dirty_heuristic};
    use std::time::{Duration as StdDuration, SystemTime};

    let tmp = TempDir::new().unwrap();
    let now_sys = SystemTime::now();
    let old_100d = now_sys - StdDuration::from_secs(100 * 86_400);
    let old_60d = now_sys - StdDuration::from_secs(60 * 86_400);

    // 1. Project A: .git/index is 100d old while nested src/lib.rs is 60d old -> dirty git + deep mtime tracked!
    let proj_a = tmp.path().join("dormant_dirty_proj");
    let proj_a_target = proj_a.join("target");
    let proj_a_src = proj_a.join("src");
    let proj_a_git = proj_a.join(".git");
    std::fs::create_dir_all(&proj_a_target).unwrap();
    std::fs::create_dir_all(&proj_a_src).unwrap();
    std::fs::create_dir_all(&proj_a_git).unwrap();
    std::fs::write(proj_a.join("Cargo.toml"), b"[package]\nname = \"demo\"\n").unwrap();
    std::fs::write(proj_a_target.join("artifact.bin"), vec![1u8; 1024 * 1024]).unwrap();
    let git_idx = proj_a_git.join("index");
    std::fs::write(&git_idx, b"idx").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&git_idx)
        .unwrap()
        .set_modified(old_100d)
        .unwrap();
    let src_file = proj_a_src.join("lib.rs");
    std::fs::write(&src_file, b"pub fn x() {}").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&src_file)
        .unwrap()
        .set_modified(old_60d)
        .unwrap();

    // Nested src/lib.rs is newer than .git/index -> dirty = Some(true)
    assert_eq!(
        detect_git_dirty_heuristic(&proj_a),
        Some(true),
        "nested src/lib.rs newer than .git/index must mark dirty"
    );
    // Project edited now has 0 idle days; 90 days later has 90 idle days!
    assert_eq!(compute_project_idle_days(&proj_a, now_sys), 0);
    assert!(
        compute_project_idle_days(&proj_a, now_sys + StdDuration::from_secs(90 * 86_400)) >= 89
    );

    // 2. Project B: malicious `.git` worktree file pointing to UNC path -> must NOT coerce SMB!
    let proj_b = tmp.path().join("unc_gitdir_proj");
    let proj_b_nm = proj_b.join("node_modules");
    std::fs::create_dir_all(&proj_b_nm).unwrap();
    std::fs::write(proj_b.join("package.json"), b"{\"name\":\"demo\"}").unwrap();
    std::fs::write(proj_b_nm.join("pkg.js"), vec![2u8; 1024 * 1024]).unwrap();
    std::fs::write(
        proj_b.join(".git"),
        r"gitdir: \\attacker.invalid\share\repo",
    )
    .unwrap();
    assert_eq!(
        detect_git_dirty_heuristic(&proj_b),
        None,
        "UNC gitdir must be rejected without SMB probe"
    );

    // Full scan_cleanup_candidates integration with dormant rule (threshold = 0 days)
    let mut cfg = KuguaGcConfig::default();
    cfg.cleanup.dormant_project_days = 0;
    cfg.cleanup.project_scan_roots = vec![tmp.path().to_path_buf()];
    let wl = WhitelistState::Healthy(cfg);
    let builtin = RulePack::builtin();
    let dormant_only_pack = RulePack {
        schema_version: builtin.schema_version,
        disk_rules: builtin
            .disk_rules
            .into_iter()
            .filter(|r| r.id == "dev.project.artifacts")
            .collect(),
        shadow_signatures: Vec::new(),
        protected_processes: Default::default(),
        protected_assets: Default::default(),
    };
    let validator = SafetyValidator::new(&dormant_only_pack, HashMap::new());
    let hal = MockSystemHal::new(true);
    let cands = scan_cleanup_candidates(
        &dormant_only_pack,
        &[],
        &wl,
        &validator,
        &hal,
        &HashMap::new(),
    );
    let a_cand = cands
        .iter()
        .find(|c| c.path == proj_a_target)
        .expect("dormant target found");
    assert_eq!(a_cand.git_dirty, Some(true));
    let b_cand = cands
        .iter()
        .find(|c| c.path == proj_b_nm)
        .expect("dormant node_modules found");
    assert_eq!(b_cand.git_dirty, None);

    // 3. AuditJournal rotation when exceeding max_bytes (64 KiB minimum floor)
    let log_path = tmp.path().join("rot_ops.jsonl");
    let audit = AuditJournal::new(log_path.clone(), 64 * 1024);
    let pad = "x".repeat(4096);
    for i in 0..20 {
        audit
            .append(&AuditRecord {
                timestamp: Utc::now(),
                plan_id: format!("rot-{i}"),
                action: "recycle_file".to_string(),
                rule_id: None,
                target: format!("file_{i}_{pad}.tmp"),
                dry_run: false,
                success: true,
                bytes_reclaimed: 100,
                restore_hint: None,
                error: None,
            })
            .unwrap();
    }
    let rotated = tmp.path().join("rot_ops.jsonl.1");
    assert!(
        rotated.exists(),
        "expected rotated backup file rot_ops.jsonl.1"
    );
    assert!(!audit.read_recent(10).unwrap().is_empty());
}

#[test]
fn r4_system_temp_container_per_file_idle_filter_and_interactive_disk_executor() {
    use kugua_domain::disk::build_cleanup_plan;
    use kugua_service::{merge_audit_logs, InteractiveDiskExecutor};
    use std::time::{Duration as StdDuration, SystemTime};

    let tmp = TempDir::new().unwrap();
    let fake_profile = tmp.path().join("user_home");
    let fake_local = fake_profile.join("AppData").join("Local");
    let fake_temp = fake_local.join("Temp");
    let fake_ollama_blobs = fake_profile.join(".ollama").join("models").join("blobs");
    std::fs::create_dir_all(&fake_temp).unwrap();
    std::fs::create_dir_all(&fake_ollama_blobs).unwrap();

    let now_sys = SystemTime::now();
    let old_5d = now_sys - StdDuration::from_secs(5 * 86_400);
    let old_45d = now_sys - StdDuration::from_secs(45 * 86_400);

    // 1. %TEMP% has 1 brand-new active file + 1 aged 5-day-old file
    let temp_fresh = fake_temp.join("active_session.tmp");
    let temp_old = fake_temp.join("stale_installer.tmp");
    std::fs::write(&temp_fresh, b"fresh-temp-data").unwrap();
    std::fs::write(&temp_old, b"old-temp-data-to-clean").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&temp_old)
        .unwrap()
        .set_modified(old_5d)
        .unwrap();

    // 2. Ollama blobs has 1 brand-new model + 1 unused 45-day-old model
    let ollama_fresh = fake_ollama_blobs.join("sha256-fresh-model");
    let ollama_old = fake_ollama_blobs.join("sha256-old-model");
    std::fs::write(&ollama_fresh, b"fresh-weights").unwrap();
    std::fs::write(&ollama_old, b"old-unused-weights").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&ollama_old)
        .unwrap()
        .set_modified(old_45d)
        .unwrap();

    let mut env_map = HashMap::new();
    env_map.insert(
        "USERPROFILE".to_string(),
        fake_profile.to_string_lossy().into_owned(),
    );
    env_map.insert(
        "LOCALAPPDATA".to_string(),
        fake_local.to_string_lossy().into_owned(),
    );
    // Point BOTH %TEMP% and %LOCALAPPDATA%\Temp to the exact same directory to test deduplication!
    env_map.insert("TEMP".to_string(), fake_temp.to_string_lossy().into_owned());

    let rule_pack = RulePack::builtin();
    let validator = SafetyValidator::new(&rule_pack, env_map.clone());
    let wl = WhitelistState::Healthy(KuguaGcConfig::default());
    let hal = Arc::new(MockSystemHal::new(true));

    // %TEMP% root itself MUST remain hard-protected from direct deletion!
    assert!(matches!(
        validator.validate_cleanup_path(&fake_temp, &wl, hal.as_ref()),
        Err(SafetyViolation::ProtectedPath(_))
    ));

    let candidates =
        scan_cleanup_candidates(&rule_pack, &[], &wl, &validator, hal.as_ref(), &env_map);

    // SystemTemp candidate MUST be found once (deduplicated) and contain ONLY `temp_old`!
    let temp_cands: Vec<_> = candidates
        .iter()
        .filter(|c| c.rule_id == "sys.windows.temp" && c.path == fake_temp)
        .collect();
    assert_eq!(
        temp_cands.len(),
        1,
        "expected deduplicated single %TEMP% candidate, got {temp_cands:?}"
    );
    assert_eq!(temp_cands[0].matched_files, vec![temp_old.clone()]);
    assert!(temp_cands[0].idle_days >= 4);

    // Ollama candidate MUST NOT be hidden by `ollama_fresh`, and MUST match ONLY `ollama_old`!
    let ollama_cand = candidates
        .iter()
        .find(|c| c.rule_id == "ai.ollama.models")
        .expect("expected 45d-old Ollama blob candidate despite fresh sibling");
    assert_eq!(ollama_cand.matched_files, vec![ollama_old.clone()]);
    assert!(ollama_cand.idle_days >= 44);

    // Execute via InteractiveDiskExecutor and verify fresh files & %TEMP% dir survive!
    let paths = AppPaths {
        config_file: tmp.path().join("kugua-gc.toml"),
        audit_log_file: tmp.path().join("user_ops.jsonl"),
        data_dir: tmp.path().to_path_buf(),
        is_portable: true,
    };
    let hal_dyn: Arc<dyn SystemHal> = hal.clone();
    let disk_exec = InteractiveDiskExecutor::new(hal_dyn, &paths);

    let plan = build_cleanup_plan(
        &[temp_cands[0].clone(), ollama_cand.clone()],
        false,
        false,
        false,
    );
    assert!(InteractiveDiskExecutor::is_disk_only_plan(&plan));
    assert!(!InteractiveDiskExecutor::is_disk_only_plan(
        &ExecutionPlan {
            plan_id: "empty".to_string(),
            created_at: Utc::now(),
            dry_run: false,
            automated: false,
            actions: Vec::new(),
        }
    ));

    // Fail-Closed state MUST block disk execution!
    let fc = WhitelistState::FailedClosed {
        reason: "corrupt".to_string(),
        fallback_view: KuguaGcConfig::default(),
    };
    assert!(matches!(
        disk_exec.execute_disk_plan(&plan, &fc),
        IpcResult::Error { ref code, .. } if code == "SAFETY_VIOLATION"
    ));

    // Healthy execution deletes ONLY aged files via Recycle Bin, preserving fresh files & %TEMP%!
    match disk_exec.execute_disk_plan(&plan, &wl) {
        IpcResult::Execution(rep) => {
            assert_eq!(rep.succeeded, 2);
            assert_eq!(rep.failed, 0);
            assert_eq!(rep.blocked, 0);
        }
        other => panic!("unexpected interactive disk exec result: {other:?}"),
    }
    assert!(fake_temp.exists(), "%TEMP% root directory MUST survive");
    assert!(temp_fresh.exists(), "fresh temp file MUST survive");
    assert!(ollama_fresh.exists(), "fresh Ollama model MUST survive");
    let recycled = hal.recycled_paths();
    assert!(
        recycled.contains(&temp_old),
        "aged temp file should be sent to Recycle Bin"
    );
    assert!(
        recycled.contains(&ollama_old),
        "aged Ollama blob should be sent to Recycle Bin"
    );

    // Merged audit log combines user + service entries newest-first
    let user_logs = disk_exec.recent_audit_logs(20);
    assert_eq!(user_logs.len(), 2);
    let older_svc = AuditRecord {
        timestamp: Utc::now() - chrono::Duration::seconds(60),
        plan_id: "svc-1".to_string(),
        action: "auto_memory_trim_Gentle".to_string(),
        rule_id: None,
        target: "2 processes".to_string(),
        dry_run: false,
        success: true,
        bytes_reclaimed: 1024,
        restore_hint: None,
        error: None,
    };
    let merged = merge_audit_logs(vec![older_svc], user_logs, 10);
    assert_eq!(merged.len(), 3);
    assert!(merged[0].timestamp >= merged[1].timestamp);
    assert!(merged[1].timestamp >= merged[2].timestamp);
}

#[test]
fn r5_fast_cleanup_scan_reports_progress_and_honors_cancel() {
    use kugua_domain::disk::{scan_cleanup_candidates_with_progress, ScanProgress};
    use std::sync::atomic::AtomicBool;
    use std::sync::Mutex;

    let tmp = TempDir::new().unwrap();
    let cache_dir = tmp.path().join("npm-cache");
    std::fs::create_dir_all(&cache_dir).unwrap();
    for i in 0..600 {
        std::fs::write(cache_dir.join(format!("blob_{i}.bin")), vec![7u8; 256]).unwrap();
    }

    let mut env_map = HashMap::new();
    env_map.insert(
        "LOCALAPPDATA".to_string(),
        tmp.path().to_string_lossy().into_owned(),
    );

    let mut pack = RulePack::builtin();
    pack.disk_rules.retain(|r| r.id == "dev.pkg.caches");
    pack.disk_rules[0].min_idle_days = 0;

    let hal = MockSystemHal::new(true);
    let wl = WhitelistState::Healthy(KuguaGcConfig::default());
    let validator = SafetyValidator::new(&pack, env_map.clone());

    let progress = Arc::new(Mutex::new(ScanProgress::default()));
    let cancel = AtomicBool::new(false);
    let cands = scan_cleanup_candidates_with_progress(
        &pack,
        &[],
        &wl,
        &validator,
        &hal,
        &env_map,
        Some(&progress),
        Some(&cancel),
    );
    assert_eq!(cands.len(), 1);
    assert_eq!(cands[0].estimated_bytes, 600 * 256);
    {
        let p = progress.lock().unwrap();
        assert!(!p.cancelled);
        assert!(p.files_scanned >= 600);
        assert_eq!(p.completed_rules, p.total_rules);
        assert_eq!(p.bytes_found, 600 * 256);
    }

    // Immediate cancellation must abort cleanly with cancelled=true.
    let cancel_now = AtomicBool::new(true);
    let cancelled_cands = scan_cleanup_candidates_with_progress(
        &pack,
        &[],
        &wl,
        &validator,
        &hal,
        &env_map,
        Some(&progress),
        Some(&cancel_now),
    );
    assert!(cancelled_cands.is_empty());
    assert!(progress.lock().unwrap().cancelled);
}

#[test]
fn r5_v1_0_0_config_without_update_flag_loads_healthy() {
    let tmp = TempDir::new().unwrap();
    let cfg_path = tmp.path().join("kugua-gc.toml");
    // Exact v1.0.0 schema without the new `check_updates_on_startup` field.
    let old_toml = r#"
schema_version = 1
language = "zh_cn"
ui_mode = "simple"
portable_mode = false

[whitelist]
excluded_processes = ["obs64.exe"]
excluded_paths = []
disabled_rule_ids = []
"#;
    std::fs::write(&cfg_path, old_toml).unwrap();
    let wl = WhitelistState::load_fail_closed(&cfg_path);
    assert!(
        wl.is_healthy(),
        "v1.0.0 config must remain Healthy on upgrade, got: {:?}",
        wl.failure_reason()
    );
    assert!(wl.config().check_updates_on_startup);
}

#[test]
fn v2_0_scan_control_throttles_and_cancels_treemap_and_dedup() {
    use kugua_domain::disk::{
        find_duplicate_files_with_control, scan_directory_treemap_with_control, ScanControl,
        ScanProgress,
    };
    use kugua_domain::types::ScanIntensity;
    use std::sync::Mutex;

    let tmp = TempDir::new().unwrap();
    let sub = tmp.path().join("payload");
    std::fs::create_dir_all(&sub).unwrap();
    let content = vec![0xABu8; 8192];
    std::fs::write(sub.join("dup_a.bin"), &content).unwrap();
    std::fs::write(sub.join("dup_b.bin"), &content).unwrap();
    std::fs::write(sub.join("unique.bin"), vec![0xCDu8; 4096]).unwrap();

    // 1. Quiet mode completes treemap & dedup cleanly with live progress
    let ctrl = ScanControl::new(ScanIntensity::Quiet);
    let progress = Arc::new(Mutex::new(ScanProgress::default()));
    let tree = scan_directory_treemap_with_control(tmp.path(), 4, 32, Some(&progress), Some(&ctrl));
    assert!(tree.size_bytes >= 8192 * 2 + 4096);
    assert!(!progress.lock().unwrap().cancelled);

    let dedup_progress = Arc::new(Mutex::new(ScanProgress::default()));
    let dups =
        find_duplicate_files_with_control(tmp.path(), 1024, Some(&dedup_progress), Some(&ctrl));
    assert_eq!(dups.len(), 1);
    assert_eq!(dups[0].paths.len(), 2);
    assert_eq!(dups[0].wasted_bytes, 8192);

    // 2. Instant cancel aborts both treemap & dedup immediately
    ctrl.request_cancel();
    let cancel_prog = Arc::new(Mutex::new(ScanProgress::default()));
    let _partial =
        scan_directory_treemap_with_control(tmp.path(), 4, 32, Some(&cancel_prog), Some(&ctrl));
    assert!(cancel_prog.lock().unwrap().cancelled);

    let cancel_dedup_prog = Arc::new(Mutex::new(ScanProgress::default()));
    let cancelled_dups =
        find_duplicate_files_with_control(tmp.path(), 1024, Some(&cancel_dedup_prog), Some(&ctrl));
    assert!(cancelled_dups.is_empty());
    assert!(cancel_dedup_prog.lock().unwrap().cancelled);
}

#[test]
fn v2_0_shadow_radar_exposes_transparent_4_dim_score_breakdown() {
    let now = Utc::now();
    let mut graph = ProcessLineageGraph::new();
    let parent = sample_proc(5000, 100, 10_000, "Cursor.exe", "Cursor.exe", 512);
    let child = sample_proc(
        5001,
        5000,
        20_000,
        "node.exe",
        "node.exe C:\\Users\\uuei\\.cursor\\mcp-server-filesystem\\index.js --stdio",
        640,
    );

    graph.reconcile_snapshot(&[parent, child.clone()], now - Duration::seconds(600));
    // Parent exits, child lingers orphaned!
    graph.reconcile_snapshot(std::slice::from_ref(&child), now - Duration::seconds(300));

    let pack = RulePack::builtin();
    let validator = SafetyValidator::new(&pack, HashMap::new());
    let cfg = KuguaGcConfig::default();
    let excluded = cfg.whitelist.normalized_process_set();

    let findings = scan_shadow_processes(
        &[child],
        &graph,
        &pack.shadow_signatures,
        &cfg.governor,
        &validator,
        &excluded,
        now,
    );
    assert_eq!(findings.len(), 1);
    let f = &findings[0];
    assert!(f.score_orphan > 0, "orphan dimension must be scored");
    assert!(
        f.score_signature > 0,
        "AI/MCP signature dimension must be scored"
    );
    let sum = (f.score_orphan as u16
        + f.score_signature as u16
        + f.score_behavior as u16
        + f.score_resource as u16)
        .min(100) as u8;
    assert_eq!(sum, f.score, "4-dim breakdown must sum to total score");
}

#[test]
fn v2_0_trim_single_process_blocks_protected_and_trims_user_app() {
    let tmp = TempDir::new().unwrap();
    let paths = AppPaths {
        data_dir: tmp.path().to_path_buf(),
        config_file: tmp.path().join("kugua-gc.toml"),
        audit_log_file: tmp.path().join("audit.jsonl"),
        is_portable: true,
    };
    let hal = Arc::new(MockSystemHal::with_realistic_sample());
    let rt = GovernorRuntime::new(hal, paths, false);

    // Protected Windows critical process MUST be rejected!
    let protected_res = rt.handle_command(IpcCommand::TrimSingleProcess {
        identity: kugua_domain::types::ProcessIdentity {
            pid: 512,
            creation_time_100ns: 1,
            normalized_image_path: r"C:\Windows\System32\csrss.exe".to_string(),
        },
        process_name: "csrss.exe".to_string(),
    });
    match protected_res {
        IpcResult::Execution(rep) => {
            assert_eq!(rep.succeeded, 0, "csrss.exe must never be trimmed");
            assert!(rep.blocked >= 1, "csrss.exe trim must be blocked");
        }
        IpcResult::Error { .. } => {}
        other => panic!("unexpected result for protected process trim: {other:?}"),
    }

    // Normal user application from realistic sample must succeed cleanly!
    let procs = match rt.handle_command(IpcCommand::ListProcesses) {
        IpcResult::Processes(p) => p,
        other => panic!("expected processes, got {other:?}"),
    };
    let user_app = procs
        .iter()
        .find(|p| !p.is_protected)
        .expect("sample must contain non-protected user app");
    let ok_res = rt.handle_command(IpcCommand::TrimSingleProcess {
        identity: user_app.identity(),
        process_name: user_app.name.clone(),
    });
    match ok_res {
        IpcResult::Execution(rep) => {
            assert_eq!(rep.succeeded, 1, "user app single trim should succeed");
        }
        other => panic!("expected Execution report, got {other:?}"),
    }
}

#[test]
fn v2_0_config_defaults_and_invalid_bezier_rejected() {
    use kugua_domain::types::{GlassMode, ScanIntensity, UiTheme};

    let tmp = TempDir::new().unwrap();
    let cfg_path = tmp.path().join("v1_1.toml");
    std::fs::write(
        &cfg_path,
        "schema_version = 1\nlanguage = \"zh_cn\"\nui_mode = \"simple\"\nportable_mode = true\ncheck_updates_on_startup = true\n\n[whitelist]\nexcluded_processes = []\nexcluded_paths = []\ndisabled_rule_ids = []\n",
    )
    .unwrap();
    let wl = WhitelistState::load_fail_closed(&cfg_path);
    assert!(wl.is_healthy(), "v1.1 config must load cleanly into v2.0");
    assert_eq!(wl.config().theme, UiTheme::Light);
    assert_eq!(wl.config().glass_mode, GlassMode::Refract);
    assert_eq!(wl.config().scan_intensity, ScanIntensity::Quiet);
    assert_eq!(wl.config().bento_order.len(), 4);

    let mut bad = KuguaGcConfig {
        bezier_easing: [1.5, 0.5, 0.5, 1.0], // x1 > 1.0 invalid!
        ..KuguaGcConfig::default()
    };
    assert!(bad.validate().is_err());

    bad.bezier_easing = [f32::NAN, 0.5, 0.5, 1.0];
    assert!(bad.validate().is_err());
}

#[test]
fn v2_2_3_bulk_system_temp_fast_cleanup_and_audit_aggregation() {
    use kugua_domain::disk::build_cleanup_plan;
    use kugua_domain::types::PlanAction;
    use std::time::{Duration as StdDuration, SystemTime};

    let tmp = TempDir::new().unwrap();
    let fake_profile = tmp.path().join("user_home");
    let fake_local = fake_profile.join("AppData").join("Local");
    let fake_temp = fake_local.join("Temp");
    let old_subdir = fake_temp.join("old_installer_dump");
    std::fs::create_dir_all(&old_subdir).unwrap();

    let old_5d = SystemTime::now() - StdDuration::from_secs(5 * 86_400);
    let fresh_file = fake_temp.join("live_session.tmp");
    std::fs::write(&fresh_file, b"active-session").unwrap();

    // Seed 130 aged temp files (>100 bulk threshold) inside a nested subdir.
    for i in 0..130 {
        let f = old_subdir.join(format!("chunk_{i:03}.tmp"));
        std::fs::write(&f, vec![b'x'; 2048]).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&f)
            .unwrap()
            .set_modified(old_5d)
            .unwrap();
    }

    let mut env_map = HashMap::new();
    env_map.insert(
        "USERPROFILE".to_string(),
        fake_profile.to_string_lossy().into_owned(),
    );
    env_map.insert(
        "LOCALAPPDATA".to_string(),
        fake_local.to_string_lossy().into_owned(),
    );
    env_map.insert("TEMP".to_string(), fake_temp.to_string_lossy().into_owned());

    let rule_pack = RulePack::builtin();
    let validator = SafetyValidator::new(&rule_pack, env_map.clone());
    let wl = WhitelistState::Healthy(KuguaGcConfig::default());
    let hal = Arc::new(MockSystemHal::new(true));

    let candidates =
        scan_cleanup_candidates(&rule_pack, &[], &wl, &validator, hal.as_ref(), &env_map);
    let temp_cand = candidates
        .iter()
        .find(|c| c.rule_id == "sys.windows.temp" && c.path == fake_temp)
        .expect("expected bulk %TEMP% candidate");
    assert_eq!(temp_cand.matched_files.len(), 130);

    // Interactive bulk SystemTemp (>100 files) MUST route to fast PermanentDeleteFile with override!
    let plan = build_cleanup_plan(std::slice::from_ref(temp_cand), false, false, false);
    assert_eq!(plan.actions.len(), 130);
    assert!(plan.actions.iter().all(|a| matches!(
        a,
        PlanAction::PermanentDeleteFile {
            explicit_user_override: true,
            ..
        }
    )));

    let audit = AuditJournal::new(tmp.path().join("bulk_audit.jsonl"), 1024 * 1024);
    let validated = validator.validate_plan(&plan, &wl, hal.as_ref()).unwrap();
    assert_eq!(validated.approved_actions().len(), 130);
    let report = execute_validated_plan(&validated, hal.as_ref(), &audit);

    assert_eq!(report.succeeded, 130);
    assert_eq!(report.failed, 0);
    assert_eq!(report.total_bytes_reclaimed, 130 * 2048);
    // Bulk report caps per-item JSON samples to keep WebView2 IPC payloads lightweight.
    assert!(report.results.len() <= 60);
    // Aggregated audit log writes 1 concise summary record instead of 130 fsyncs.
    let logs = audit.read_recent(50).unwrap();
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].bytes_reclaimed, 130 * 2048);
    // Fresh file & %TEMP% root MUST survive, while emptied nested subdir is pruned!
    assert!(fake_temp.exists());
    assert!(fresh_file.exists());
    assert!(!old_subdir.exists());
}

#[test]
fn v2_2_4_parallel_treemap_speed_accuracy_and_persistent_cache() {
    use kugua_domain::disk::{
        scan_directory_treemap_with_control, CachedTreemapSnapshot, ScanControl, ScanProgress,
        TreemapCacheStore,
    };
    use kugua_domain::types::ScanIntensity;
    use std::sync::Mutex;

    let tmp = TempDir::new().unwrap();
    let root = tmp.path();

    // Create a multi-branch tree extending PAST max_depth=4 (6 levels deep) + WinSxS blackhole
    let deep_dir = root
        .join("alpha")
        .join("b")
        .join("c")
        .join("d")
        .join("e")
        .join("f");
    std::fs::create_dir_all(&deep_dir).unwrap();
    let winsxs = root.join("Windows").join("WinSxS");
    std::fs::create_dir_all(&winsxs).unwrap();
    std::fs::write(winsxs.join("hardlink_blob.dll"), vec![0u8; 99_999]).unwrap();

    let mut expected_bytes = 0u64;
    let mut expected_files = 0u64;

    // 400 files spread across shallow and deep folders
    for branch in ["alpha", "beta", "gamma", "delta"] {
        let bdir = root.join(branch).join("sub");
        std::fs::create_dir_all(&bdir).unwrap();
        for i in 0..80 {
            let sz = 1024 + (i as usize * 17);
            std::fs::write(bdir.join(format!("f_{i}.dat")), vec![0x2Au8; sz]).unwrap();
            expected_bytes += sz as u64;
            expected_files += 1;
        }
    }
    for i in 0..80 {
        let sz = 2048;
        std::fs::write(deep_dir.join(format!("deep_{i}.bin")), vec![0x55u8; sz]).unwrap();
        expected_bytes += sz as u64;
        expected_files += 1;
    }

    // 1. Quiet mode must accurately sum deep files beyond max_depth, skip WinSxS, and finish fast
    let quiet_ctrl = ScanControl::new(ScanIntensity::Quiet);
    let quiet_prog = Arc::new(Mutex::new(ScanProgress::default()));
    let t0 = std::time::Instant::now();
    let quiet_tree =
        scan_directory_treemap_with_control(root, 4, 32, Some(&quiet_prog), Some(&quiet_ctrl));
    let quiet_elapsed = t0.elapsed();
    assert_eq!(quiet_tree.size_bytes, expected_bytes);
    assert_eq!(quiet_tree.file_count, expected_files);
    assert!(
        quiet_elapsed < std::time::Duration::from_secs(5),
        "Quiet scan took too long on 400 files: {quiet_elapsed:?}"
    );

    // 2. Balanced parallel scan must match Quiet totals identically
    let bal_ctrl = ScanControl::new(ScanIntensity::Balanced);
    let bal_prog = Arc::new(Mutex::new(ScanProgress::default()));
    let bal_tree =
        scan_directory_treemap_with_control(root, 4, 32, Some(&bal_prog), Some(&bal_ctrl));
    assert_eq!(bal_tree.size_bytes, expected_bytes);
    assert_eq!(bal_tree.file_count, expected_files);

    // 3. Persistent TreemapCacheStore atomic round-trip + deletion pruning
    let cache_path = tmp.path().join("cache").join("treemap-cache.json");
    let mut store = TreemapCacheStore::default();
    store.upsert(CachedTreemapSnapshot {
        root: root.to_string_lossy().into_owned(),
        scanned_at: Utc::now(),
        elapsed_ms: quiet_elapsed.as_millis() as u64,
        engine: "parallel_fs".to_string(),
        cancelled: false,
        tree: bal_tree.clone(),
    });
    store.save_atomic(&cache_path).unwrap();

    let mut reloaded = TreemapCacheStore::load_optional(&cache_path);
    let latest = reloaded
        .latest()
        .expect("expected persisted treemap snapshot");
    assert_eq!(latest.engine, "parallel_fs");
    assert_eq!(latest.tree.size_bytes, expected_bytes);
    assert_eq!(latest.tree.file_count, expected_files);

    // Prune `beta` branch and verify root size/files shrink accurately
    let beta_path = root.join("beta");
    let beta_bytes = latest
        .tree
        .children
        .iter()
        .find(|c| c.path == beta_path)
        .map(|c| c.size_bytes)
        .expect("beta child present");
    assert!(reloaded.prune_deleted_paths(std::slice::from_ref(&beta_path)));
    let after = reloaded.latest().unwrap();
    assert_eq!(after.tree.size_bytes, expected_bytes - beta_bytes);
    assert_eq!(after.tree.file_count, expected_files - 80);
}

#[test]
fn v2_2_5_high_precision_filetime_roundtrip_freeze_and_trim() {
    // Real 2026 Windows 57-bit FILETIME (> JavaScript Number.MAX_SAFE_INTEGER = 9_007_199_254_740_991)
    let filetime_2026: u64 = 134_114_512_345_678_917;
    assert!(filetime_2026 > 9_007_199_254_740_991);

    let tmp = TempDir::new().unwrap();
    let paths = AppPaths {
        data_dir: tmp.path().to_path_buf(),
        config_file: tmp.path().join("kugua-gc.toml"),
        audit_log_file: tmp.path().join("audit.jsonl"),
        is_portable: true,
    };
    let hal = Arc::new(MockSystemHal::new(true));
    let chrome = sample_proc(
        101_300,
        1000,
        filetime_2026,
        "chrome.exe",
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        1300,
    );
    hal.insert_process(chrome.clone());

    let runtime = GovernorRuntime::new(hal.clone(), paths, false);
    let id = chrome.identity();
    assert_eq!(id.creation_time_100ns, filetime_2026);
    assert_eq!(id.normalized_image_path, r"c:\tools\chrome.exe");

    let trim_res = runtime.handle_command(IpcCommand::TrimSingleProcess {
        identity: id.clone(),
        process_name: "chrome.exe".to_string(),
    });
    match trim_res {
        IpcResult::Execution(rep) => {
            assert_eq!(rep.succeeded, 1, "trim should succeed: {rep:?}");
            assert_eq!(rep.blocked, 0);
            assert!(
                rep.total_bytes_reclaimed > 0,
                "trim must reclaim > 0 bytes: {rep:?}"
            );
        }
        other => panic!("expected Execution report, got {other:?}"),
    }

    let freeze_res = runtime.handle_command(IpcCommand::FreezeProcess {
        identity: id.clone(),
        process_name: "chrome.exe".to_string(),
        trim_after_suspend: true,
    });
    assert!(
        matches!(freeze_res, IpcResult::Ack { .. }),
        "freeze should succeed with 57-bit FILETIME identity, got {freeze_res:?}"
    );

    let thaw_res = runtime.handle_command(IpcCommand::ThawProcess {
        identity: id,
        process_name: "chrome.exe".to_string(),
    });
    assert!(
        matches!(thaw_res, IpcResult::Ack { .. }),
        "thaw should succeed with 57-bit FILETIME identity, got {thaw_res:?}"
    );
}
