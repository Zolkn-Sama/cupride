//! Snippets LSP : texte à insérer avec des zones à remplir (`$1`, `${2:valeur}`,
//! `${3|un,deux|}`, `$0`), parcourues avec Tab une fois insérées.

use std::collections::BTreeMap;
use std::ops::Range;

use cupride_text::{Assoc, Edit};

/// Un snippet analysé : son texte, et les zones de chaque numéro (plusieurs zones d'un même
/// numéro sont éditées ensemble).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snippet {
    pub text: String,
    /// Zones par numéro, en octets dans `text`. `0` : la position finale.
    pub stops: BTreeMap<u32, Vec<Range<usize>>>,
}

impl Snippet {
    /// Analyse `source` (syntaxe des snippets LSP). Les variables (`$TM_FILENAME`,
    /// `${CLIPBOARD:défaut}`) prennent leur valeur par défaut, ou rien.
    pub fn parse(source: &str) -> Self {
        let mut parser = Parser {
            chars: source.chars().collect(),
            at: 0,
            text: String::new(),
            stops: BTreeMap::new(),
        };
        parser.parse_until(None);
        Self {
            text: parser.text,
            stops: parser.stops,
        }
    }

    /// Zones dans l'ordre de parcours : 1, 2, … puis 0 (la fin, ajoutée au bout du texte s'il
    /// n'y en a pas).
    pub fn ordered_stops(&self) -> Vec<Vec<Range<usize>>> {
        let mut ordered: Vec<Vec<Range<usize>>> = self
            .stops
            .iter()
            .filter(|(n, _)| **n != 0)
            .map(|(_, ranges)| ranges.clone())
            .collect();
        ordered.push(
            self.stops
                .get(&0)
                .cloned()
                .unwrap_or_else(|| std::iter::once(self.text.len()..self.text.len()).collect()),
        );
        ordered
    }
}

struct Parser {
    chars: Vec<char>,
    at: usize,
    text: String,
    stops: BTreeMap<u32, Vec<Range<usize>>>,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    /// Lit jusqu'à `end` (exclu), ou la fin.
    fn parse_until(&mut self, end: Option<char>) {
        while let Some(c) = self.peek() {
            if Some(c) == end {
                return;
            }
            self.at += 1;
            match c {
                '\\' => {
                    // `\$`, `\}`, `\\` : le caractère lui-même.
                    if let Some(next) = self
                        .peek()
                        .filter(|n| matches!(n, '$' | '}' | '\\' | ',' | '|'))
                    {
                        self.at += 1;
                        self.text.push(next);
                    } else {
                        self.text.push('\\');
                    }
                }
                '$' => self.dollar(),
                c => self.text.push(c),
            }
        }
    }

    fn number(&mut self) -> Option<u32> {
        let start = self.at;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.at += 1;
        }
        (self.at > start)
            .then(|| self.chars[start..self.at].iter().collect::<String>())
            .and_then(|n| n.parse().ok())
    }

    fn name(&mut self) -> String {
        let start = self.at;
        while self
            .peek()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            self.at += 1;
        }
        self.chars[start..self.at].iter().collect()
    }

    fn add_stop(&mut self, number: u32, range: Range<usize>) {
        self.stops.entry(number).or_default().push(range);
    }

    fn dollar(&mut self) {
        match self.peek() {
            Some(c) if c.is_ascii_digit() => {
                let number = self.number().unwrap_or(0);
                let at = self.text.len();
                self.add_stop(number, at..at);
            }
            Some('{') => {
                self.at += 1;
                if let Some(number) = self.number() {
                    let start = self.text.len();
                    match self.peek() {
                        Some(':') => {
                            self.at += 1;
                            self.parse_until(Some('}'));
                        }
                        Some('|') => {
                            // Choix : le premier.
                            self.at += 1;
                            let mut first = true;
                            while let Some(c) = self.peek() {
                                self.at += 1;
                                match c {
                                    '|' => break,
                                    ',' => first = false,
                                    '\\' => {
                                        if let Some(next) = self.peek() {
                                            self.at += 1;
                                            if first {
                                                self.text.push(next);
                                            }
                                        }
                                    }
                                    c if first => self.text.push(c),
                                    _ => {}
                                }
                            }
                        }
                        _ => {}
                    }
                    if self.peek() == Some('}') {
                        self.at += 1;
                    }
                    let end = self.text.len();
                    self.add_stop(number, start..end);
                } else {
                    // Variable : sa valeur par défaut éventuelle.
                    let _name = self.name();
                    if self.peek() == Some(':') {
                        self.at += 1;
                        self.parse_until(Some('}'));
                    } else {
                        // Transformations et autres : ignorées jusqu'à l'accolade.
                        while self.peek().is_some_and(|c| c != '}') {
                            self.at += 1;
                        }
                    }
                    if self.peek() == Some('}') {
                        self.at += 1;
                    }
                }
            }
            Some(c) if c.is_ascii_alphabetic() || c == '_' => {
                let _name = self.name();
            }
            _ => self.text.push('$'),
        }
    }
}

/// Snippet inséré dans un document : ses zones restantes, à parcourir avec Tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnippetSession {
    /// Zones, dans l'ordre de parcours, en octets dans le document.
    pub stops: Vec<Vec<Range<usize>>>,
    /// Zone en cours.
    pub index: usize,
}

impl SnippetSession {
    /// Décale les zones après les modifications `edits` : un texte tapé au bord d'une zone en
    /// fait partie.
    pub fn map(&mut self, edits: &[Edit]) {
        for ranges in &mut self.stops {
            for range in ranges.iter_mut() {
                for edit in edits {
                    range.start = edit.map_offset(range.start, Assoc::Before);
                    range.end = edit.map_offset(range.end, Assoc::After).max(range.start);
                }
            }
        }
    }

    /// Plages de la zone en cours.
    pub fn current(&self) -> &[Range<usize>] {
        self.stops.get(self.index).map_or(&[], Vec::as_slice)
    }

    /// La zone en cours est la dernière (la position finale) : le snippet est fini.
    pub fn is_last(&self) -> bool {
        self.index + 1 >= self.stops.len()
    }

    /// La position `offset` est-elle dans une zone du snippet ?
    pub fn contains(&self, offset: usize) -> bool {
        self.stops
            .iter()
            .flatten()
            .any(|r| r.start <= offset && offset <= r.end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stops(snippet: &Snippet) -> Vec<(u32, Vec<&str>)> {
        snippet
            .stops
            .iter()
            .map(|(n, ranges)| {
                (
                    *n,
                    ranges.iter().map(|r| &snippet.text[r.clone()]).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn zones_et_valeurs() {
        let snippet = Snippet::parse("fn ${1:nom}(${2:arg}: ${3|u8,u16|}) {\n    $0\n}");
        assert_eq!(snippet.text, "fn nom(arg: u8) {\n    \n}");
        assert_eq!(
            stops(&snippet),
            [
                (0, vec![""]),
                (1, vec!["nom"]),
                (2, vec!["arg"]),
                (3, vec!["u8"])
            ]
        );
        let ordered = snippet.ordered_stops();
        assert_eq!(&snippet.text[ordered[0][0].clone()], "nom");
        assert_eq!(ordered.last().unwrap()[0], 22..22);
    }

    #[test]
    fn zones_repetees_imbriquees_et_echappements() {
        let snippet =
            Snippet::parse("${1:a} = $1; ${2:f(${3:x})} \\$5 \\} ${TM_FILENAME} ${VAR:défaut}");
        assert_eq!(snippet.text, "a = ; f(x) $5 }  défaut");
        assert_eq!(
            stops(&snippet)[0],
            (1, vec!["a", ""]),
            "même numéro : zones liées"
        );
        assert_eq!(stops(&snippet)[1], (2, vec!["f(x)"]));
        assert_eq!(stops(&snippet)[2], (3, vec!["x"]));
        // Sans $0 : fin du texte.
        let end = snippet.ordered_stops().last().unwrap()[0].clone();
        assert_eq!(end, snippet.text.len()..snippet.text.len());
        assert_eq!(Snippet::parse("prix : 5$").text, "prix : 5$");
    }

    #[test]
    fn zones_decalees_par_la_frappe() {
        let one = |r: Range<usize>| std::iter::once(r).collect::<Vec<_>>();
        let mut session = SnippetSession {
            stops: vec![one(3..6), one(10..10)],
            index: 0,
        };
        // Texte tapé à la fin de la première zone : elle s'agrandit ; la suivante se décale.
        session.map(&[Edit::insert(6, "xy")]);
        assert_eq!(session.stops, [one(3..8), one(12..12)]);
        // Zone remplacée entièrement.
        session.map(&[Edit {
            start: 3,
            removed: "nomxy".to_owned(),
            inserted: "z".to_owned(),
        }]);
        assert_eq!(session.stops[0], one(3..4));
        assert!(session.contains(4) && !session.contains(5));
    }
}
