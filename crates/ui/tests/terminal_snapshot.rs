//! Captures du terminal intégré, rendues hors écran dans `target/cupride-snapshots/`.
//!
//! Un vrai shell tourne dans la vue ; sa sortie est interprétée puis dessinée. Sur une machine
//! sans GPU, les tests sont ignorés.

#![cfg(unix)]

use std::rc::Rc;
use std::time::{Duration, Instant};

use cupride_core::Editor;
use cupride_render::{Gpu, OFFSCREEN_FORMAT, OffscreenTarget, Rect, Renderer, TextSystem};
use cupride_terminal::{Shell, Waker};
use cupride_ui::{
    PanelContext, PanelView, TerminalLaunch, TerminalView, Terminals, Theme, ViewSettings,
};

fn save_png(name: &str, (width, height): (u32, u32), pixels: &[u8]) {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/cupride-snapshots");
    std::fs::create_dir_all(&dir).expect("dossier des captures");
    let file = std::fs::File::create(dir.join(format!("{name}.png"))).expect("fichier de capture");
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(pixels))
        .expect("écriture de la capture");
}

/// Lance `shell` dans une vue de terminal de `width`×`height`, attend que l'écran contienne
/// `ready` (après avoir tapé `input`), puis capture l'image. `None` sans GPU.
fn capture(
    name: &str,
    shell: Shell,
    (width, height): (u32, u32),
    input: &[&str],
    ready: &str,
) -> Option<Vec<u8>> {
    let gpu = match Gpu::headless() {
        Ok(gpu) => gpu,
        Err(error) => {
            eprintln!("test ignoré, pas de GPU : {error}");
            return None;
        }
    };
    let mut editor = Editor::new();
    editor.new_document();
    editor.execute("terminal new").expect("terminal new");
    let panel = editor.active_panel().expect("panneau");
    let terminals = Terminals::shared(Waker::none());
    terminals.borrow_mut().set_launch(TerminalLaunch {
        shell,
        cwd: None,
        scrollback: 1000,
    });
    let theme = Theme::default();
    let mut text = TextSystem::new();
    let mut view = TerminalView::new(panel, Rc::clone(&terminals), ViewSettings::default(), 1.0);
    view.set_bounds(Rect::new(0.0, 0.0, width as f32, height as f32));
    let cx = PanelContext {
        editor: &editor,
        panel,
        theme: &theme,
        focused: true,
        cursors_visible: true,
    };
    let start = Instant::now();
    let mut typed = 0;
    loop {
        terminals.borrow_mut().poll();
        view.prepare(&mut text, &cx);
        let screen = terminals
            .borrow()
            .get(panel)
            .map(|s| s.emulator().screen_text())
            .unwrap_or_default();
        if typed < input.len() && start.elapsed() > Duration::from_millis(500 * (typed as u64 + 1))
        {
            view.text(input[typed]);
            typed += 1;
        }
        if typed == input.len() && screen.contains(ready) {
            // Laisse le programme finir de dessiner.
            std::thread::sleep(Duration::from_millis(300));
            terminals.borrow_mut().poll();
            view.prepare(&mut text, &cx);
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "« {ready} » jamais affiché : {screen:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let target = OffscreenTarget::new(&gpu, width, height);
    let mut renderer = Renderer::new(&gpu, OFFSCREEN_FORMAT);
    let mut frame = cupride_render::Frame::new(theme.background);
    view.draw(frame.base(), &cx);
    renderer
        .render(&gpu, &mut text, &target.view, target.size(), &frame)
        .expect("rendu");
    let pixels = target.read_rgba(&gpu).expect("relecture de l'image");
    save_png(name, (width, height), &pixels);
    Some(pixels)
}

/// Couleurs 16, 256 et 24 bits, inversion et soulignement dans un vrai shell.
#[test]
fn terminal_en_couleurs() {
    let script = "printf '\\033[1;31mrouge gras\\033[0m \\033[42m vert \\033[0m \\033[4msouligné\\033[0m \\033[7minversé\\033[0m\\n'; \
                  for i in $(seq 16 51); do printf \"\\033[48;5;${i}m  \"; done; printf '\\033[0m\\n'; \
                  printf '\\033[38;2;255;136;0mrgb 24 bits\\033[0m — 日本語 é\\nfin\\n'";
    let Some(pixels) = capture(
        "terminal_couleurs",
        Shell::new("/bin/sh", ["-c", script]),
        (640, 200),
        &[],
        "fin",
    ) else {
        return;
    };
    // Le fond vert (couleur ANSI 2 de la palette sombre) et l'orange 24 bits sont dessinés.
    let has = |rgb: [u8; 3]| {
        pixels
            .chunks(4)
            .filter(|p| p[..3].iter().zip(rgb).all(|(a, b)| a.abs_diff(b) <= 3))
            .count()
    };
    assert!(has([0x98, 0xc3, 0x79]) > 50, "fond vert absent");
    assert!(has([255, 136, 0]) > 5, "texte orange absent");
}

/// vim et top dans le terminal (machine locale : `cargo test -p cupride-ui --test
/// terminal_snapshot -- --ignored`).
#[test]
#[ignore = "lance vim et top : à regarder sur une machine de développement"]
fn programmes_interactifs() {
    let dir = tempfile_dir();
    let file = dir.join("exemple.rs");
    std::fs::write(&file, "fn main() {\n    println!(\"bonjour\");\n}\n").expect("fichier");
    capture(
        "terminal_vim",
        Shell::new(
            "vim",
            ["-u", "NONE", "-N", "+syntax on", file.to_str().unwrap()],
        ),
        (800, 300),
        &[],
        "bonjour",
    );
    capture(
        "terminal_top",
        Shell::new("top", Vec::<String>::new()),
        (900, 400),
        &[],
        "PID",
    );
}

fn tempfile_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join("cupride-terminal-snapshot");
    std::fs::create_dir_all(&dir).expect("dossier temporaire");
    dir
}
