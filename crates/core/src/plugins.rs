//! Ce que le noyau sait des plugins : leurs commandes, leurs raccourcis par défaut, et les
//! modifications qu'ils demandent sur les documents.
//!
//! Les plugins eux-mêmes sont exécutés par l'application (`cupride-plugin-host`). Une commande
//! d'un plugin est une commande comme les autres (`<plugin> <commande>`) : palette, raccourcis,
//! ligne de commande et CLI externe ; l'exécuter dépose une demande
//! ([`UiRequest::PluginCommand`]) que l'application transmet au plugin.

use std::sync::Arc;

use clap::{Arg, ArgAction};
use cupride_text::{Edit, EditKind, Rope, Selection, TextBuffer};

use crate::command::{CommandDef, CommandError, CommandOutput};
use crate::editor::{DocumentId, Editor};
use crate::ui_request::UiRequest;

/// Remplacement demandé par un plugin : (ligne, colonne) de début et de fin, nouveau texte.
pub type PluginEdit = (((u32, u32), (u32, u32)), String);

/// Commande déclarée par un plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginCommandDecl {
    /// Nom, sans le préfixe du plugin.
    pub name: String,
    /// Description, affichée dans la palette.
    pub description: String,
    /// Arguments : nom, aide, obligatoire.
    pub arguments: Vec<(String, String, bool)>,
    /// Raccourci par défaut.
    pub default_keys: Option<String>,
}

/// Position (ligne, colonne à partir de 0 ; colonne en caractères) de l'octet `offset`.
pub fn position_of(text: &Rope, offset: usize) -> (u32, u32) {
    let offset = offset.min(text.len_bytes());
    let line = text.byte_to_line(offset).unwrap_or_default();
    let start = text.line_to_byte(line).unwrap_or_default();
    let column = text.slice(start..offset).map_or(0, |s| s.chars().count());
    (
        u32::try_from(line).unwrap_or(u32::MAX),
        u32::try_from(column).unwrap_or(u32::MAX),
    )
}

/// Octet de la position (`line`, `column`) ; une colonne au-delà de la ligne est ramenée à sa
/// fin, une ligne au-delà du texte à la fin du texte.
pub fn offset_of(text: &Rope, (line, column): (u32, u32)) -> usize {
    let line = line as usize;
    if line >= text.len_lines() {
        return text.len_bytes();
    }
    let start = text.line_to_byte(line).unwrap_or_default();
    let content = text.line(line).unwrap_or_default();
    let content = content.trim_end_matches(['\n', '\r']);
    let bytes: usize = content
        .chars()
        .take(column as usize)
        .map(char::len_utf8)
        .sum();
    start + bytes
}

impl Editor {
    /// Enregistre la commande `<plugin> <nom>`. Le nom du plugin ne peut pas être celui d'un
    /// groupe de l'IDE (`file`, `edit`…) : ses commandes ne masquent jamais les commandes
    /// natives.
    pub fn register_plugin_command(
        &mut self,
        plugin: &str,
        command: &PluginCommandDecl,
    ) -> Result<(), CommandError> {
        let native = self
            .commands()
            .list()
            .any(|c| c.group() == plugin && !self.plugin_groups.contains(plugin));
        if native {
            return Err(CommandError::Failed(format!(
                "le plugin « {plugin} » porte le nom d'un groupe de commandes de l'IDE"
            )));
        }
        let full = format!("{plugin} {}", command.name);
        // Déjà enregistrée (le plugin l'a déclarée dans son manifeste et la réenregistre) :
        // la description la plus récente l'emporte.
        self.commands_mut().unregister(&full);
        let (owner, name) = (plugin.to_owned(), command.name.clone());
        let names: Vec<String> = command.arguments.iter().map(|a| a.0.clone()).collect();
        let names = Arc::new(names);
        let mut def = CommandDef::new(
            plugin,
            command.name.clone(),
            command.description.clone(),
            move |editor, args| {
                let mut arguments = Vec::new();
                for name in names.iter() {
                    if let Some(values) = args.get_many::<String>(name) {
                        arguments.extend(values.cloned());
                    }
                }
                editor.request_ui(UiRequest::PluginCommand {
                    plugin: owner.clone(),
                    command: name.clone(),
                    arguments,
                });
                Ok(CommandOutput::None)
            },
        );
        let count = command.arguments.len();
        for (index, (name, help, required)) in command.arguments.iter().enumerate() {
            let mut arg = Arg::new(name.clone())
                .help(help.clone())
                .required(*required);
            // Le dernier argument prend le reste de la ligne.
            if index + 1 == count {
                arg = arg
                    .num_args(0..)
                    .action(ArgAction::Append)
                    .trailing_var_arg(true);
            }
            def = def.arg(arg);
        }
        self.commands_mut().register(def)?;
        self.plugin_groups.insert(plugin.to_owned());
        Ok(())
    }

    /// Texte de l'élément `<plugin>.<id>` de la barre d'état ; vide : retiré.
    pub fn set_plugin_status(&mut self, name: &str, text: &str) {
        if text.is_empty() {
            self.plugin_status.remove(name);
        } else {
            self.plugin_status.insert(name.to_owned(), text.to_owned());
        }
    }

    /// Texte de l'élément `<plugin>.<id>` de la barre d'état.
    pub fn plugin_status(&self, name: &str) -> Option<&str> {
        self.plugin_status.get(name).map(String::as_str)
    }

    /// Un paquet de langage vient d'être installé : les documents ouverts redétectent leur
    /// langage et refont leur analyse ; leur serveur de langage est lancé s'il y en a un.
    pub fn language_installed(&mut self, name: &str) {
        for (_, document) in &mut self.documents {
            document.refresh_language(name);
        }
        self.sync_lsp();
        self.flush_events();
    }

    /// Retire toutes les commandes du plugin `plugin`.
    pub fn unregister_plugin_commands(&mut self, plugin: &str) {
        let names: Vec<String> = self
            .commands()
            .list()
            .filter(|c| c.group() == plugin)
            .map(|c| c.full_name())
            .collect();
        for name in names {
            self.commands_mut().unregister(&name);
        }
        self.plugin_groups.remove(plugin);
    }

    /// Remplace les raccourcis du script d'initialisation ; ceux de la configuration restent
    /// prioritaires. Renvoie les raccourcis invalides.
    pub fn set_script_bindings(
        &mut self,
        bindings: Vec<(String, String)>,
    ) -> Vec<crate::keymap::KeymapIssue> {
        self.script_bindings = bindings;
        let config = self.config().clone();
        self.apply_config(config)
    }

    /// Raccourcis par défaut des plugins : (touches, commande). Placés entre ceux de l'IDE et
    /// ceux de l'utilisateur, qui les remplacent.
    pub fn set_plugin_bindings(
        &mut self,
        bindings: Vec<(String, String)>,
    ) -> Vec<crate::keymap::KeymapIssue> {
        self.plugin_bindings = bindings;
        let config = self.config().clone();
        self.apply_config(config)
    }

    /// Identifiant numérique d'un document, pour les plugins.
    pub fn document_raw_id(id: DocumentId) -> u64 {
        use slotmap::Key;
        id.data().as_ffi()
    }

    /// Document d'un identifiant numérique donné aux plugins.
    pub fn document_from_raw(&self, raw: u64) -> Option<DocumentId> {
        let id = DocumentId::from(slotmap::KeyData::from_ffi(raw));
        self.document(id).map(|_| id)
    }

    /// Remplacements demandés par un plugin dans le document `raw`, en une seule modification
    /// annulable ; refusés si le document a changé depuis `revision`. Plages : (ligne, colonne)
    /// de début et de fin, colonnes en caractères.
    pub fn apply_plugin_edits(
        &mut self,
        raw: u64,
        revision: u64,
        edits: &[PluginEdit],
    ) -> Result<(), CommandError> {
        let id = self
            .document_from_raw(raw)
            .ok_or_else(|| CommandError::Failed(format!("document {raw} fermé")))?;
        let document = self
            .document_mut(id)
            .ok_or_else(|| CommandError::Failed(format!("document {raw} fermé")))?;
        if document.revision() != revision {
            return Err(CommandError::Failed(format!(
                "document modifié entre-temps (révision {}, attendue {revision})",
                document.revision()
            )));
        }
        let mut ranges: Vec<(std::ops::Range<usize>, &str)> = edits
            .iter()
            .map(|((start, end), text)| {
                let buffer = document.buffer();
                (
                    offset_of(buffer, *start)..offset_of(buffer, *end),
                    text.as_str(),
                )
            })
            .collect();
        // De la fin vers le début : les positions des suivantes ne bougent pas.
        ranges.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
        document.transact(EditKind::Other, |buffer, tx| {
            for (range, text) in &ranges {
                let edit = Edit::replace(buffer, range.clone(), *text)?;
                tx.apply(buffer, edit)?;
            }
            Ok(())
        })?;
        self.flush_events();
        Ok(())
    }

    /// Sélections d'un document en positions (ligne, colonne), la principale d'abord.
    pub fn plugin_selections(&self, id: DocumentId) -> Vec<((u32, u32), (u32, u32))> {
        let Some(document) = self.document(id) else {
            return Vec::new();
        };
        let buffer = document.buffer();
        let selections = document.selections();
        let primary = selections.primary();
        std::iter::once(primary)
            .chain(selections.iter().cloned().filter(|s| *s != primary))
            .map(|s: Selection| {
                let range = s.range();
                (
                    position_of(buffer, range.start),
                    position_of(buffer, range.end),
                )
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_en_caracteres() {
        let text = Rope::from_text("aé😀b\nligne 2\n");
        assert_eq!(position_of(&text, 0), (0, 0));
        assert_eq!(position_of(&text, 7), (0, 3), "après l'emoji");
        assert_eq!(position_of(&text, 9), (1, 0));
        assert_eq!(offset_of(&text, (0, 3)), 7);
        assert_eq!(offset_of(&text, (0, 99)), 8, "fin de ligne, avant le saut");
        assert_eq!(offset_of(&text, (1, 5)), 14);
        assert_eq!(offset_of(&text, (9, 0)), text.len_bytes());
    }

    #[test]
    fn commandes_des_plugins() {
        let mut e = Editor::new();
        let command = PluginCommandDecl {
            name: "dire".to_owned(),
            description: "Dit bonjour".to_owned(),
            arguments: vec![("qui".to_owned(), "Qui saluer".to_owned(), false)],
            default_keys: Some("mod+shift+y".to_owned()),
        };
        e.register_plugin_command("bonjour", &command).unwrap();
        e.execute("bonjour dire le monde").unwrap();
        assert_eq!(
            e.take_ui_requests(),
            [UiRequest::PluginCommand {
                plugin: "bonjour".to_owned(),
                command: "dire".to_owned(),
                arguments: vec!["le".to_owned(), "monde".to_owned()],
            }]
        );
        // Réenregistrée : remplacée, sans erreur.
        e.register_plugin_command("bonjour", &command).unwrap();
        // Un plugin ne prend pas le nom d'un groupe de l'IDE.
        assert!(e.register_plugin_command("file", &command).is_err());
        // Raccourci par défaut, que l'utilisateur peut remplacer.
        e.set_plugin_bindings(vec![("mod+shift+y".to_owned(), "bonjour dire".to_owned())]);
        let platform = crate::keymap::Platform::current();
        let keys = crate::keymap::KeySequence::parse("mod+shift+y", platform).unwrap();
        assert_eq!(e.keymap().command_for(&keys), Some("bonjour dire"));
        let mut config = e.config().clone();
        config
            .keys
            .insert("mod+shift+y".to_owned(), "file save".to_owned());
        e.apply_config(config);
        assert_eq!(e.keymap().command_for(&keys), Some("file save"));
        e.unregister_plugin_commands("bonjour");
        assert!(e.execute("bonjour dire").is_err());
    }

    #[test]
    fn modifications_des_plugins() {
        let mut e = Editor::new();
        let id = e.insert_document(crate::Document::from_text("un deux\ntrois\n"));
        let raw = Editor::document_raw_id(id);
        assert_eq!(e.document_from_raw(raw), Some(id));
        let revision = e.document(id).unwrap().revision();
        e.apply_plugin_edits(
            raw,
            revision,
            &[
                (((0, 0), (0, 2)), "UN".to_owned()),
                (((1, 0), (1, 5)), "TROIS".to_owned()),
            ],
        )
        .unwrap();
        let document = e.document(id).unwrap();
        assert_eq!(document.buffer().to_string(), "UN deux\nTROIS\n");
        // Ancienne révision : refusé.
        assert!(e.apply_plugin_edits(raw, revision, &[]).is_err());
        // Une seule modification annulable.
        e.execute("edit undo").unwrap();
        assert_eq!(
            e.document(id).unwrap().buffer().to_string(),
            "un deux\ntrois\n"
        );
    }
}
