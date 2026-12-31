//! Transport LSP : un flux d'octets arbitraire envoyé par un serveur (en-têtes, longueur, JSON)
//! ne fait jamais paniquer ni abandonner le lecteur, et tout message lu se réécrit à l'identique.
#![no_main]

use std::io::BufReader;

use cupride_lsp::jsonrpc::{read_message, write_message};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let mut reader = BufReader::new(data);
    while let Ok(Some(message)) = read_message(&mut reader) {
        let mut written = Vec::new();
        write_message(&mut written, &message).expect("écriture en mémoire");
        let reread = read_message(&mut BufReader::new(written.as_slice()))
            .expect("relecture d'un message écrit")
            .expect("message présent");
        assert_eq!(reread, message);
    }
});
