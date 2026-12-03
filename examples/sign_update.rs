//! Assina o instalador da release: grava `<instalador>.sig` (hex, uma linha).
//!
//! `HUB_UPDATE_KEY` guarda a semente em hex. A chave publica e lida de `assets/update.pub` em
//! tempo de execucao (nao `include_bytes!`): assim o exemplo compila antes do passo D1.

#[allow(dead_code)] // cada exemplo usa so parte do arquivo
#[path = "../src/update/release.rs"]
mod release;

use std::env;
use std::fs;
use std::path::Path;
use std::process::ExitCode;

use ed25519_dalek::{Signer, SigningKey};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let [installer, version] = args.as_slice() else {
        eprintln!(
            "uso: sign_update <instalador> <versao>  (HUB_UPDATE_KEY guarda a chave privada)"
        );
        return ExitCode::FAILURE;
    };
    let Some(version) = release::Version::parse(version) else {
        eprintln!("nao e uma versao: {version}");
        return ExitCode::FAILURE;
    };
    let Some(seed) = env::var("HUB_UPDATE_KEY")
        .ok()
        .and_then(|key| release::from_hex(&key))
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
    else {
        eprintln!("HUB_UPDATE_KEY deve guardar a chave privada de 32 bytes em hex");
        return ExitCode::FAILURE;
    };
    let key = SigningKey::from_bytes(&seed);
    let public_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("update.pub");
    let public: [u8; 32] = match fs::read(&public_path).map(<[u8; 32]>::try_from) {
        Ok(Ok(public)) => public,
        _ => {
            eprintln!("{} ausente ou invalido", public_path.display());
            return ExitCode::FAILURE;
        }
    };
    if key.verifying_key().to_bytes() != public {
        eprintln!("HUB_UPDATE_KEY nao combina com assets/update.pub");
        return ExitCode::FAILURE;
    }
    let bytes = match fs::read(installer) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("nao deu para ler {installer}: {error}");
            return ExitCode::FAILURE;
        }
    };
    let message = release::signed_message(version, &release::sha256_hex(&bytes));
    let signature = key.sign(&message).to_bytes();
    if !release::verify(&bytes, version, &signature, &public) {
        eprintln!("a assinatura nao confere");
        return ExitCode::FAILURE;
    }
    let path = format!("{installer}.sig");
    if let Err(error) = fs::write(&path, format!("{}\n", release::to_hex(&signature))) {
        eprintln!("nao deu para gravar {path}: {error}");
        return ExitCode::FAILURE;
    }
    println!("{path}");
    ExitCode::SUCCESS
}
