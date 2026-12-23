// SPDX-License-Identifier: GPL-2.0-or-later
//! `pingpong agent start` and the start after a reboot, with a folder that isn't there. tmux is a stand-in
//! that writes down what it's asked: no agent is started.
#![cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

#[test]
fn an_agents_folder_has_to_be_there() {
    let home = std::env::temp_dir().join(format!("pingpong-start-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let (config, bin, asked) = (home.join("settings"), home.join("bin"), home.join("asked"));
    for dir in [&config, &bin, &home.join("work/my app")] {
        std::fs::create_dir_all(dir).unwrap();
    }
    for (name, text) in [("tmux", format!("#!/bin/sh\necho \"$@\" >> '{}'\ncase \"$*\" in *list-*|*has-session*) exit 1;; esac\n", asked.display())), ("pingpong", "#!/bin/sh\n".into()), ("claude", "#!/bin/sh\n".into())] {
        std::fs::write(bin.join(name), text).unwrap();
        std::fs::set_permissions(bin.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    // SAFETY: this file's only test, before it starts a thread
    unsafe {
        for name in ["PINGPONG_AGENT", "PINGPONG_STAGING", "PINGPONG_AGENT_PERMISSIONS", "TMUX", "TMUX_PANE", "XDG_CONFIG_HOME"] {
            std::env::remove_var(name);
        }
        std::env::set_var("PINGPONG_CONFIG_DIR", &config);
        std::env::set_var("HOME", &home);
        std::env::set_var("TMUX_TMPDIR", &home);
        std::env::set_var("PATH", format!("{}:/usr/bin:/bin", bin.display()));
    }
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_pingpong")).args(["agent", "start"]).args(args).current_dir(home.join("work")).output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr))
    };
    let sessions = || std::fs::read_to_string(&asked).unwrap_or_default().lines().filter(|l| l.starts_with("new-session")).map(String::from).collect::<Vec<_>>();
    let kept = || std::fs::read_to_string(config.join("agents")).unwrap_or_default();

    std::fs::write(home.join("work/file"), "").unwrap();
    for args in [&["kite", "/nowhere/app", "--ask"][..], &["kite", "/nowhere/app", "--bypass"], &["kite", "~/nowhere", "--turns", "cat"], &["kite", "file", "--run", "cat"]] {
        let (ok, said) = run(args);
        assert!(!ok && said.contains(&format!("the folder {} isn't there", args[1])) && said.contains("nothing was started"), "{args:?}: {said}");
    }
    assert!(sessions().is_empty() && kept().is_empty(), "{:?} {}", sessions(), kept());

    // one that's there is given in full, however it was named: a restart isn't in the same place
    for (i, dir) in ["my app", "~/work/my app", "./my app/"].into_iter().enumerate() {
        let (ok, said) = run(&["kite", dir, "--turns", "cat"]);
        let full = home.join("work/my app").display().to_string();
        assert!(ok && sessions().len() == i + 1 && sessions()[i].contains(&format!("-c {full} ")) && kept().starts_with(&format!("kite\t{full}\t")), "{dir}: {said} {:?} {}", sessions(), kept());
    }

    // a program that ends at once (the stand-in lists no session) is no agent, and it's said how to see why
    let (ok, said) = run(&["gone", "my app", "--run", "cat -x"]);
    let full = home.join("work/my app").display().to_string();
    assert!(!ok && said.contains(&format!("gone ended as soon as it started. To see why, run its command yourself in {full}: cat -x")), "{said}");
    assert!(kept().contains(&format!("gone\t{full}\t\tcat -x\tended=yes")), "{}", kept());
    // one that was ended starts again by its name alone: its program, in its folder
    std::fs::write(config.join("agents"), kept().replace("pingpong turns kite cat", "pingpong turns kite cat\tended=yes")).unwrap();
    let (ok, said) = run(&["kite"]);
    assert!(ok && said.contains(&format!("kite is starting in {full} (pingpong turns kite cat)")) && sessions().last().unwrap().contains(&format!("-c {full} ")), "{said}");
    assert!(!kept().lines().any(|l| l.starts_with("kite") && l.contains("ended")), "{}", kept());

    // after a restart: the one whose folder is gone isn't started, stays remembered, and it's said why
    let before = sessions().len();
    std::fs::write(config.join("agents"), kept() + "wren\t/nowhere/app\t\tpingpong turns wren cat\n").unwrap();
    let failed = pingpong::chat::bring_back();
    assert!(failed.len() == 1 && failed[0].0 == "wren" && failed[0].1.starts_with("wren wasn't brought back after the restart: the folder /nowhere/app isn't there"), "{failed:?}");
    assert!(sessions().len() == before + 1 && sessions()[before].contains("pp-kite") && kept().contains("wren\t/nowhere/app\t"), "{:?} {}", sessions(), kept());
    // A replace leaves readers of the old inode with a complete copy.
    let hosts = config.join("hosts.toml");
    let old = config.join("previous");
    std::fs::write(&hosts, "[settings]\nmachine_name='old'\n").unwrap();
    std::fs::hard_link(&hosts, &old).unwrap();
    let mut edited = pingpong::config::Config::load();
    edited.settings.machine_name = "new".into();
    edited.save().unwrap();
    assert_eq!(std::fs::read_to_string(old).unwrap(), "[settings]\nmachine_name='old'\n");
    assert_eq!(pingpong::config::Config::load().settings.machine_name, "new");
    let dotfiles = home.join("dotfiles");
    std::fs::create_dir_all(&dotfiles).unwrap();
    let real = dotfiles.join("hosts.toml");
    std::fs::rename(&hosts, &real).unwrap();
    std::os::unix::fs::symlink("../dotfiles/hosts.toml", &hosts).unwrap();
    edited.settings.machine_name = "linked".into();
    edited.save().unwrap();
    assert!(hosts.is_symlink());
    assert!(std::fs::read_to_string(&real).unwrap().contains("linked"));
    std::fs::write(&hosts, "[broken").unwrap();
    let broken = pingpong::config::Config::load();
    assert!(broken.unreadable.as_deref().unwrap().contains("repaired or removed"));
    assert!(broken.save().is_err());
    std::fs::write(&hosts, [0xff]).unwrap();
    let broken = pingpong::config::Config::load();
    assert!(broken.unreadable.is_some());
    assert!(broken.save().is_err());
    assert_eq!(std::fs::read(hosts).unwrap(), [0xff]);
    // Stopped agents can still have data, even when there is no tmux session to collide with.
    std::fs::create_dir_all(config.join("notes")).unwrap();
    let book = config.join("notes/spare.txt");
    std::fs::write(&book, "keep me").unwrap();
    assert!(pingpong::chat::rename("kite", "spare").is_err());
    assert_eq!(std::fs::read_to_string(&book).unwrap(), "keep me");
    std::fs::remove_file(book).unwrap();
    std::fs::create_dir_all(config.join("inbox")).unwrap();
    let waiting = config.join("inbox/spare");
    std::fs::write(&waiting, "keep me too").unwrap();
    assert!(pingpong::chat::rename("kite", "spare").is_err());
    assert_eq!(std::fs::read_to_string(&waiting).unwrap(), "keep me too");
    std::fs::remove_file(waiting).unwrap();
    pingpong::chat::rename("kite", "spare").unwrap();
    assert!(kept().contains("pingpong turns spare cat"));
    assert!(!pingpong::chat::inbox_unread(&config.join("inbox"), "spare").iter().any(|l| l.text.starts_with("/rename ")));
    // The bundled helper's conversation must not be inherited when its old name is reused.
    let api = home.join(".config/pingpong/api");
    std::fs::create_dir_all(api.join("spare")).unwrap();
    std::fs::write(api.join("spare/history"), "earlier answer").unwrap();
    std::fs::write(config.join("agents"), kept().replace("turns spare cat", "turns spare pingpong-api ask spare")).unwrap();
    std::fs::write(bin.join("tmux"), "#!/bin/sh\necho '[ready]'\n").unwrap();
    let pending = config.join("turns-pending");
    std::fs::create_dir_all(&pending).unwrap();
    std::fs::write(pending.join("spare"), "held").unwrap();
    pingpong::chat::rename("spare", "robin").unwrap();
    assert!(!pending.join("spare").exists());
    assert_eq!(std::fs::read_to_string(pending.join("robin")).unwrap(), "held");
    assert!(!api.join("spare").exists());
    assert_eq!(std::fs::read_to_string(api.join("robin/history")).unwrap(), "earlier answer");
    assert!(kept().contains("pingpong turns robin pingpong-api ask robin"));
    let _ = std::fs::remove_dir_all(&home);
}
