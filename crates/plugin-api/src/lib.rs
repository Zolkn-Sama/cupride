//! API des plugins de CuprIDE : interfaces WIT versionnées.
//!
//! Le fichier [`WIT`] (`wit/cupride.wit`) décrit tout ce qu'un plugin peut demander à l'hôte et
//! ce que l'hôte appelle chez lui (le monde `plugin`). Sa version, [`API_VERSION`], suit les
//! règles de [`ApiVersion::accepts`] : un plugin construit pour une version compatible est
//! chargé, sinon il est refusé avec une explication.
//!
//! Voir `docs/plugins.md` pour la description de l'API et les règles de compatibilité.

use std::fmt;
use std::str::FromStr;

/// Description WIT de l'API.
pub const WIT: &str = include_str!("../wit/cupride.wit");

/// Nom du paquet WIT.
pub const PACKAGE: &str = "cupride:plugin";

/// Version de l'API fournie par cet hôte.
pub const API_VERSION: ApiVersion = ApiVersion::new(0, 1, 0);

/// Version de l'API : `majeure.mineure.correctif`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ApiVersion {
    /// Changements incompatibles (fonction retirée ou modifiée).
    pub major: u32,
    /// Ajouts compatibles (nouvelle fonction, nouvelle interface).
    pub minor: u32,
    /// Corrections sans changement des interfaces (documentation, comportement corrigé).
    pub patch: u32,
}

/// Version d'API mal écrite.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "version d'API invalide : « {0} » (attendu : majeure.mineure.correctif, par exemple 0.1.0)"
)]
pub struct ParseVersionError(String);

/// Plugin construit pour une version d'API que l'hôte ne fournit pas.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Incompatibility {
    /// Version majeure différente (ou mineure différente avant 1.0) : interfaces changées.
    #[error(
        "le plugin utilise l'API {plugin}, incompatible avec celle de l'IDE ({host}) : plugin à mettre à jour"
    )]
    Changed {
        /// Version du plugin.
        plugin: ApiVersion,
        /// Version de l'hôte.
        host: ApiVersion,
    },
    /// Le plugin utilise des ajouts plus récents que l'hôte.
    #[error(
        "le plugin demande l'API {plugin}, plus récente que celle de l'IDE ({host}) : IDE à mettre à jour"
    )]
    Newer {
        /// Version du plugin.
        plugin: ApiVersion,
        /// Version de l'hôte.
        host: ApiVersion,
    },
}

impl ApiVersion {
    /// Version `major.minor.patch`.
    pub const fn new(major: u32, minor: u32, patch: u32) -> Self {
        Self {
            major,
            minor,
            patch,
        }
    }

    /// Un hôte de cette version peut-il charger un plugin construit pour `plugin` ?
    ///
    /// - même version majeure ; avant 1.0, même version mineure (tout changement peut y être
    ///   incompatible) ;
    /// - à partir de 1.0, version mineure du plugin inférieure ou égale à celle de l'hôte : un
    ///   plugin ancien fonctionne avec un hôte plus récent, pas l'inverse ;
    /// - le correctif n'intervient jamais.
    pub fn accepts(self, plugin: ApiVersion) -> Result<(), Incompatibility> {
        let host = self;
        if plugin.major != host.major || (host.major == 0 && plugin.minor != host.minor) {
            return Err(Incompatibility::Changed { plugin, host });
        }
        if plugin.minor > host.minor {
            return Err(Incompatibility::Newer { plugin, host });
        }
        Ok(())
    }
}

impl fmt::Display for ApiVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

impl FromStr for ApiVersion {
    type Err = ParseVersionError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let error = || ParseVersionError(text.to_owned());
        let mut parts = text.trim().split('.');
        let mut next = || -> Result<u32, ParseVersionError> {
            let part = parts.next().ok_or_else(error)?;
            if part.is_empty() || (part.len() > 1 && part.starts_with('0')) {
                return Err(error());
            }
            part.parse().map_err(|_| error())
        };
        let version = Self::new(next()?, next()?, next()?);
        if parts.next().is_some() {
            return Err(error());
        }
        Ok(version)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(text: &str) -> ApiVersion {
        text.parse().unwrap()
    }

    #[test]
    fn lecture_des_versions() {
        assert_eq!(v("0.1.0"), ApiVersion::new(0, 1, 0));
        assert_eq!(v(" 12.3.45 ").to_string(), "12.3.45");
        for bad in ["", "1", "1.2", "1.2.3.4", "1.x.0", "01.2.3", "-1.0.0"] {
            assert!(bad.parse::<ApiVersion>().is_err(), "{bad}");
        }
    }

    #[test]
    fn compatibilite_avant_1_0() {
        let host = v("0.3.2");
        assert!(host.accepts(v("0.3.0")).is_ok());
        assert!(host.accepts(v("0.3.9")).is_ok(), "correctif sans effet");
        assert!(matches!(
            host.accepts(v("0.2.0")),
            Err(Incompatibility::Changed { .. })
        ));
        assert!(matches!(
            host.accepts(v("0.4.0")),
            Err(Incompatibility::Changed { .. })
        ));
    }

    #[test]
    fn compatibilite_a_partir_de_1_0() {
        let host = v("1.4.0");
        assert!(host.accepts(v("1.0.0")).is_ok(), "plugin plus ancien");
        assert!(host.accepts(v("1.4.7")).is_ok());
        let newer = host.accepts(v("1.5.0")).unwrap_err();
        assert!(matches!(newer, Incompatibility::Newer { .. }));
        assert!(newer.to_string().contains("IDE à mettre à jour"));
        assert!(matches!(
            host.accepts(v("2.0.0")),
            Err(Incompatibility::Changed { .. })
        ));
    }

    #[test]
    fn version_du_wit() {
        let declared = format!("package {PACKAGE}@{API_VERSION};");
        assert!(WIT.contains(&declared), "le WIT doit déclarer {declared}");
    }
}
