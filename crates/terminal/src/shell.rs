//! Programme lancé dans un terminal.

use portable_pty::CommandBuilder;

/// Programme lancé dans un terminal : le shell de l'utilisateur, ou un programme choisi.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shell {
    /// Programme choisi ; `None` : le shell de l'utilisateur.
    program: Option<String>,
    /// Arguments.
    args: Vec<String>,
    /// Variables d'environnement ajoutées.
    env: Vec<(String, String)>,
}

impl Shell {
    /// Shell de l'utilisateur : `$SHELL` s'il est exécutable, sinon celui de la base des
    /// utilisateurs, lancé en shell de connexion (Unix) ; `%ComSpec%`, sinon `cmd.exe`
    /// (Windows).
    pub fn user_default() -> Self {
        Self::default()
    }

    /// Programme `program` (cherché dans le `PATH` s'il n'a pas de chemin) avec ses arguments.
    pub fn new(
        program: impl Into<String>,
        args: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            program: Some(program.into()),
            args: args.into_iter().map(Into::into).collect(),
            env: Vec::new(),
        }
    }

    /// Ligne de commande `line`, lancée par le shell du système : `sh -c` (Unix), `cmd /C`
    /// (Windows).
    pub fn command_line(line: &str) -> Self {
        if cfg!(windows) {
            Self::new("cmd.exe", ["/C", line])
        } else {
            Self::new("/bin/sh", ["-c", line])
        }
    }

    /// Avec ces variables d'environnement en plus.
    pub fn with_env(mut self, env: impl IntoIterator<Item = (String, String)>) -> Self {
        self.env.extend(env);
        self
    }

    /// Shell de la configuration (`[terminal] shell` et `shell_args`) : un programme vide donne
    /// le shell de l'utilisateur, avec les arguments s'il y en a.
    pub fn from_config(program: &str, args: &[String]) -> Self {
        let program = program.trim();
        Self {
            program: (!program.is_empty()).then(|| program.to_owned()),
            args: args.to_vec(),
            env: Vec::new(),
        }
    }

    /// Vrai pour le shell de l'utilisateur, sans programme choisi.
    pub fn is_user_default(&self) -> bool {
        self.program.is_none()
    }

    /// Programme lancé : celui choisi, ou le shell de l'utilisateur trouvé sur ce système.
    pub fn program(&self) -> String {
        match &self.program {
            Some(program) => program.clone(),
            None => CommandBuilder::new_default_prog().get_shell(),
        }
    }

    /// Arguments.
    pub fn args(&self) -> &[String] {
        &self.args
    }

    /// Commande à lancer dans le pseudo-terminal.
    pub(crate) fn command(&self) -> CommandBuilder {
        let mut command = if self.program.is_none() && self.args.is_empty() {
            // Shell de l'utilisateur, en shell de connexion sous Unix (argv0 « -zsh »), comme
            // le lancent les autres terminaux : son profil est lu.
            CommandBuilder::new_default_prog()
        } else {
            let mut command = CommandBuilder::new(self.program());
            command.args(&self.args);
            command
        };
        for (key, value) in &self.env {
            command.env(key, value);
        }
        command
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programme_vide_donne_le_shell_de_l_utilisateur() {
        let shell = Shell::from_config("  ", &[]);
        assert!(shell.is_user_default());
        assert_eq!(shell, Shell::user_default());
        assert!(!shell.program().is_empty());
        assert!(shell.command().is_default_prog());
    }

    #[test]
    fn programme_de_la_configuration() {
        let shell = Shell::from_config("fish", &["--private".to_owned()]);
        assert!(!shell.is_user_default());
        assert_eq!(shell.program(), "fish");
        assert_eq!(shell.args(), ["--private"]);
        assert_eq!(shell.command().get_argv(), &["fish", "--private"]);
    }

    #[test]
    fn arguments_seuls_appliques_au_shell_de_l_utilisateur() {
        let shell = Shell::from_config("", &["-i".to_owned()]);
        let command = shell.command();
        assert!(!command.is_default_prog());
        let argv = command.get_argv();
        assert_eq!(argv[0].to_string_lossy(), shell.program());
        assert_eq!(argv[1], "-i");
    }

    #[cfg(unix)]
    #[test]
    fn shell_de_l_utilisateur_sous_unix() {
        // `$SHELL` s'il est exécutable, sinon la base des utilisateurs : toujours un chemin.
        assert!(Shell::user_default().program().starts_with('/'));
    }
}
