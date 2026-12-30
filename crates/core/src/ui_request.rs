//! Demandes faites à l'interface par les commandes.
//!
//! Le noyau n'a pas d'interface : une commande comme `ui command-line` dépose une demande, que
//! l'application lit après chaque commande (`Editor::take_ui_requests`) et exécute.

/// Ce que l'interface doit faire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiRequest {
    /// Ouvrir la ligne de commande, préremplie avec ce texte.
    CommandLine(String),
    /// Ouvrir la palette de commandes.
    Palette,
    /// Ouvrir l'ouverture rapide de fichiers.
    QuickOpen,
    /// Ouvrir le plan du document actif (symboles).
    Outline,
    /// Ouvrir le sélecteur des symboles du projet.
    WorkspaceSymbols,
    /// Ouvrir le sélecteur des actions de code reçues.
    CodeActions,
    /// Ouvrir la barre de recherche, préremplie avec ce motif.
    Find(String),
    /// Ouvrir la barre de recherche avec le champ de remplacement.
    Replace(String),
    /// Lancer la recherche dans le projet en cours (dans un thread), de ce numéro.
    ProjectSearch(u64),
    /// Montrer ce fichier ou ce dossier dans l'explorateur (dossiers parents dépliés).
    Reveal(std::path::PathBuf),
    /// Exécuter la commande `command` du plugin `plugin`.
    PluginCommand {
        /// Plugin.
        plugin: String,
        /// Commande, sans le préfixe du plugin.
        command: String,
        /// Arguments.
        arguments: Vec<String>,
    },
    /// Gérer les plugins (`plugin …`).
    Plugin(PluginAction),
    /// Gérer les paquets (`pkg …`).
    Package(PackageAction),
    /// Lancer une tâche dans un terminal.
    RunTask(TaskRun),
    /// Agir sur le terminal du panneau `panel`.
    Terminal {
        /// Panneau du terminal.
        panel: cupride_layout::PanelId,
        /// Action.
        action: TerminalAction,
    },
    /// Placer la fenêtre sur l'écran `monitor` (numéro, à partir de 1).
    PlaceWindow {
        /// Fenêtre à placer.
        window: cupride_layout::WindowId,
        /// Numéro de l'écran.
        monitor: usize,
    },
    /// Vérifier tout de suite si une nouvelle version de CuprIDE est publiée.
    CheckUpdates,
}

/// Action sur un terminal, faite par l'interface qui tient son processus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalAction {
    /// Copier la sélection.
    Copy,
    /// Coller le presse-papiers.
    Paste,
    /// Effacer l'écran et l'historique.
    Clear,
    /// Relancer le shell.
    Restart,
    /// Chercher ce texte dans la sortie, en remontant.
    Find(String),
    /// Occurrence suivante (plus bas).
    FindNext,
    /// Occurrence précédente (plus haut).
    FindPrevious,
}

/// Tâche à lancer dans un terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRun {
    /// Nom de la tâche : le terminal qui l'a déjà lancée est réutilisé.
    pub name: String,
    /// Ligne de commande, pour le shell.
    pub command: String,
    /// Dossier où la lancer.
    pub cwd: std::path::PathBuf,
    /// Variables d'environnement ajoutées.
    pub env: Vec<(String, String)>,
}

/// Gestion des plugins, faite par l'application qui les exécute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginAction {
    /// Plugins installés : état, version, chargement.
    List,
    /// Permissions déclarées par un plugin, et celles accordées.
    Permissions(String),
    /// Accorder à un plugin toutes les permissions de son manifeste.
    Grant(String),
    /// Retirer une permission à un plugin.
    Revoke {
        /// Plugin.
        plugin: String,
        /// Permission (`clipboard`, `files:${project}`…).
        permission: String,
    },
    /// Réactiver un plugin désactivé (il sera rechargé à son prochain déclencheur).
    Enable(String),
    /// Désactiver un plugin.
    Disable(String),
    /// Recharger un plugin depuis son dossier (développement).
    Reload(String),
}

/// Gestion des paquets, faite par l'application en arrière-plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageAction {
    /// Installer des paquets (`nom` ou `nom@versions`) ; `yes` : permissions acceptées.
    Install {
        /// Paquets demandés.
        names: Vec<String>,
        /// Permissions des plugins acceptées.
        yes: bool,
    },
    /// Mettre à jour l'index, puis ces paquets (tous si vide).
    Update {
        /// Paquets à mettre à jour.
        names: Vec<String>,
        /// Permissions des nouvelles versions acceptées.
        yes: bool,
    },
    /// Désinstaller un paquet.
    Remove(String),
    /// Chercher dans le registre.
    Search(String),
    /// Paquets installés.
    List,
    /// Fiche d'un paquet.
    Info(String),
    /// Revenir à la version précédente.
    Rollback(String),
    /// Relire l'index du registre au lancement, sans message (hors ligne : le cache), pour
    /// signaler les versions installées retirées ; puis suggérer les paquets de `suggest`.
    Refresh {
        /// Projet pour lequel suggérer des paquets.
        suggest: Option<std::path::PathBuf>,
    },
    /// Suggérer les paquets de langage des fichiers du projet `project` (`automatic` : à
    /// l'ouverture, silencieux sans suggestion).
    Suggest {
        /// Dossier du projet.
        project: std::path::PathBuf,
        /// Suggestion automatique (ouverture du projet).
        automatic: bool,
    },
    /// Préparer la publication d'un paquet (dossier source, projet par défaut).
    Publish {
        /// Dossier du paquet.
        dir: Option<std::path::PathBuf>,
        /// Identifiant de la clé de l'auteur.
        key_id: String,
        /// Adresse où les archives seront déposées.
        archives: Option<String>,
    },
}
