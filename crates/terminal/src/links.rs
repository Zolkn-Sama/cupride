//! Liens dans la sortie : adresses web, et chemins de fichiers suivis d'une ligne (et d'une
//! colonne), aux formats des compilateurs et des outils.

use std::ops::Range;
use std::sync::OnceLock;

use regex::Regex;

/// Lien trouvé dans une ligne de la sortie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    /// Adresse web (`http`, `https`, `file`).
    Url(String),
    /// Fichier, à la ligne et la colonne indiquées (à partir de 1).
    Path {
        /// Chemin tel qu'écrit (relatif au dossier du terminal, ou absolu).
        path: String,
        /// Ligne.
        line: usize,
        /// Colonne, si elle est donnée.
        column: Option<usize>,
    },
}

fn url_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r#"\b(?:https?|file)://[^\s<>"'`(){}\[\]]+"#).expect("expression valide")
    })
}

/// `chemin:ligne[:colonne]` (gcc, rustc, grep -n…) et `chemin(ligne[,colonne])` (MSVC).
fn path_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(
            r"(?P<path>(?:[A-Za-z]:[\\/]|~[\\/]|\.{1,2}[\\/]|[\\/])?[\w.@+\-]+(?:[\\/][\w.@+\-]+)*)(?::(?P<line>\d+)(?::(?P<column>\d+))?|\((?P<pline>\d+)(?:,(?P<pcolumn>\d+))?\))",
        )
        .expect("expression valide")
    })
}

/// Liens de `text`, avec leur place (en caractères).
pub fn find_links(text: &str) -> Vec<(Range<usize>, Link)> {
    let chars = |byte: usize| text[..byte].chars().count();
    let mut links: Vec<(Range<usize>, Link)> = Vec::new();
    for found in url_regex().find_iter(text) {
        // Ponctuation de fin de phrase : pas dans l'adresse.
        let url = found
            .as_str()
            .trim_end_matches(['.', ',', ';', ':', '!', '?']);
        let start = chars(found.start());
        links.push((
            start..start + url.chars().count(),
            Link::Url(url.to_owned()),
        ));
    }
    for captures in path_regex().captures_iter(text) {
        let (Some(whole), Some(path)) = (captures.get(0), captures.name("path")) else {
            continue;
        };
        let range = chars(whole.start())..chars(whole.end());
        // Dans une adresse déjà trouvée, ou une heure (12:30:45), ou sans extension ni dossier.
        if links
            .iter()
            .any(|(r, _)| r.start < range.end && range.start < r.end)
        {
            continue;
        }
        let path_text = path.as_str();
        let looks_like_file = path_text.contains(['/', '\\', '.'])
            && !path_text.chars().all(|c| c.is_ascii_digit() || c == '.');
        if !looks_like_file {
            continue;
        }
        let number = |name: &str| {
            captures
                .name(name)
                .and_then(|m| m.as_str().parse::<usize>().ok())
        };
        let Some(line) = number("line").or_else(|| number("pline")) else {
            continue;
        };
        links.push((
            range,
            Link::Path {
                path: path_text.to_owned(),
                line: line.max(1),
                column: number("column").or_else(|| number("pcolumn")),
            },
        ));
    }
    links.sort_by_key(|(range, _)| range.start);
    links
}

/// Lien de `text` qui couvre le caractère d'indice `index`.
pub fn link_at(text: &str, index: usize) -> Option<Link> {
    find_links(text)
        .into_iter()
        .find(|(range, _)| range.contains(&index))
        .map(|(_, link)| link)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(path: &str, line: usize, column: Option<usize>) -> Link {
        Link::Path {
            path: path.to_owned(),
            line,
            column,
        }
    }

    #[test]
    fn adresses() {
        let text = "voir https://exemple.org/doc?x=1, puis (http://a.b/c).";
        let links = find_links(text);
        assert_eq!(links.len(), 2);
        assert_eq!(
            links[0].1,
            Link::Url("https://exemple.org/doc?x=1".to_owned())
        );
        assert_eq!(links[1].1, Link::Url("http://a.b/c".to_owned()));
        assert_eq!(&text[5..5 + 27], "https://exemple.org/doc?x=1");
        assert_eq!(links[0].0, 5..32);
    }

    #[test]
    fn chemins_des_compilateurs() {
        assert_eq!(
            link_at("  --> src/main.rs:3:18", 8),
            Some(path("src/main.rs", 3, Some(18)))
        );
        assert_eq!(
            link_at("main.c:4: error: x", 0),
            Some(path("main.c", 4, None))
        );
        assert_eq!(
            link_at(r"C:\projet\a.cpp(12,5): error C2065", 3),
            Some(path(r"C:\projet\a.cpp", 12, Some(5)))
        );
        assert_eq!(
            link_at("/usr/include/stdio.h:10:2", 20),
            Some(path("/usr/include/stdio.h", 10, Some(2)))
        );
        assert_eq!(
            link_at("../lib/x.py:7", 1),
            Some(path("../lib/x.py", 7, None))
        );
    }

    #[test]
    fn ce_qui_n_est_pas_un_lien() {
        assert_eq!(find_links("il est 12:30:45"), []);
        assert_eq!(find_links("version 1.2:3"), []);
        assert_eq!(find_links("Compiling demo v0.1.0"), []);
        assert_eq!(link_at("src/main.rs:3 et la suite", 15), None);
    }

    #[test]
    fn indices_en_caracteres() {
        let text = "é → src/é.rs:2";
        let links = find_links(text);
        assert_eq!(links.len(), 1, "{links:?}");
        assert_eq!(links[0].0, 4..14);
        assert_eq!(link_at(text, 6), Some(path("src/é.rs", 2, None)));
    }
}
