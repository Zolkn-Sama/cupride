//! Statut Git en arrière-plan : le parcours du dossier de travail ne bloque jamais l'interface.
//!
//! Une seule demande à la fois : le noyau n'en prépare pas d'autre tant que le résultat n'a pas
//! été rendu, et regroupe celles arrivées entre-temps.

use std::sync::{Arc, Mutex};

use cupride_core::git::{GitRequest, GitUpdate};

/// Exécute les demandes Git dans un thread à part.
#[derive(Debug, Default)]
pub(crate) struct GitWorker {
    done: Arc<Mutex<Option<GitUpdate>>>,
}

impl GitWorker {
    /// Lance `request` ; `wake` est appelé depuis le thread quand le résultat attend.
    /// Renvoie le résultat tout de suite si le thread n'a pas pu être créé.
    pub(crate) fn start(
        &self,
        request: GitRequest,
        wake: impl Fn() + Send + 'static,
    ) -> Option<GitUpdate> {
        let done = Arc::clone(&self.done);
        let spawned = std::thread::Builder::new()
            .name("cupride-git".to_owned())
            .spawn({
                let request = request.clone();
                move || {
                    let update = request.run();
                    if let Ok(mut slot) = done.lock() {
                        *slot = Some(update);
                    }
                    wake();
                }
            });
        match spawned {
            Ok(_) => None,
            Err(error) => {
                tracing::warn!("statut Git en arrière-plan impossible : {error}");
                Some(request.run())
            }
        }
    }

    /// Résultat arrivé, s'il y en a un.
    pub(crate) fn take(&self) -> Option<GitUpdate> {
        self.done.lock().ok()?.take()
    }
}
