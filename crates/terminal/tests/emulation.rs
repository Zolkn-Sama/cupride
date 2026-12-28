//! Pseudo-terminal et émulateur ensemble : la sortie d'un vrai processus interprétée, et les
//! réponses de l'émulateur écrites au processus (ConPTY les attend sous Windows).

use std::thread;
use std::time::{Duration, Instant};

use cupride_terminal::{Effect, Emulator, Event, Palette, Pty, Rgb, Shell, Size, Waker};

const TIMEOUT: Duration = Duration::from_secs(20);

/// Fait tourner `pty` dans `emulator` jusqu'à la fin du processus ; vrai s'il s'est terminé.
fn run(pty: &Pty, emulator: &mut Emulator) -> bool {
    let start = Instant::now();
    while start.elapsed() < TIMEOUT {
        for event in pty.events() {
            match event {
                Event::Output(bytes) => {
                    for effect in emulator.advance(&bytes) {
                        if let Effect::Reply(reply) = effect {
                            pty.write(reply);
                        }
                    }
                }
                Event::Exited(_) => return true,
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    false
}

#[test]
fn sortie_d_un_processus_interpretee() {
    let shell = if cfg!(windows) {
        Shell::new(
            "powershell.exe",
            [
                "-NoProfile",
                "-Command",
                "Write-Host \"$([char]27)[31mrouge$([char]27)[0m normal\"",
            ],
        )
    } else {
        Shell::new(
            "/bin/sh",
            ["-c", "printf '\\033[31mrouge\\033[0m normal\\n'"],
        )
    };
    let size = Size::new(10, 60);
    let pty = Pty::spawn(&shell, None, size, Waker::none()).unwrap();
    let mut emulator = Emulator::new(size, 100);
    assert!(
        run(&pty, &mut emulator),
        "le processus aurait dû se terminer"
    );

    let screen = emulator.screen_text();
    let line = (0..10)
        .find(|&l| emulator.row_text(l).contains("rouge normal"))
        .unwrap_or_else(|| panic!("sortie absente de l'écran : {screen:?}"));
    let row = emulator.row(line);
    let start = emulator.row_text(line).find("rouge").unwrap();
    let palette = Palette::default();
    // Rouge de la palette (ConPTY peut le réécrire en vif ou en 256 couleurs).
    assert_ne!(row[start].fg, palette.foreground);
    assert!(
        row[start].fg.r > 0 && row[start].fg.g == 0,
        "{:?}",
        row[start].fg
    );
    assert_eq!(row[start + "rouge ".len()].fg, palette.foreground);
}

#[cfg(unix)]
#[test]
fn reponse_de_l_emulateur_lue_par_le_processus() {
    // Le programme demande la position du curseur et affiche la réponse reçue.
    let shell = Shell::new(
        "/bin/sh",
        [
            "-c",
            "stty raw -echo; printf 'ab\\033[6n'; r=$(dd bs=1 count=6 2>/dev/null); \
             stty sane; printf '\\r\\nréponse:%s\\n' \"$(printf '%s' \"$r\" | tr -d '\\033')\"",
        ],
    );
    let size = Size::new(10, 60);
    let pty = Pty::spawn(&shell, None, size, Waker::none()).unwrap();
    let mut emulator = Emulator::new(size, 100);
    assert!(run(&pty, &mut emulator));
    assert!(
        emulator.screen_text().contains("réponse:[1;3R"),
        "{:?}",
        emulator.screen_text()
    );
}

#[test]
fn palette_appliquee_a_la_sortie() {
    let mut emulator = Emulator::new(Size::new(2, 10), 0);
    emulator.set_palette(Palette {
        foreground: Rgb::hex(0x102030),
        ..Palette::default()
    });
    emulator.advance(b"x");
    assert_eq!(emulator.row(0)[0].fg, Rgb::hex(0x102030));
}
