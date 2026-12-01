//! Gera o par de chaves da atualizacao (passo D1 do dono; nunca rodado por automacao).
//!
//! A semente (privada) vai para um arquivo FORA do repositorio; a chave publica crua vai para
//! `assets/update.pub`. Recusa sobrescrever qualquer um dos dois: trocar a publica depois faz
//! todo hub instalado recusar atualizacoes.

#[allow(dead_code)] // cada exemplo usa so parte do arquivo
#[path = "../src/update/release.rs"]
mod release;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ed25519_dalek::SigningKey;

fn main() -> ExitCode {
    let Some(secret) = env::args().nth(1) else {
        eprintln!("uso: update_key <arquivo da chave privada, fora do repositorio>");
        return ExitCode::FAILURE;
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let secret = absolute(Path::new(&secret));
    // Uma chave privada dentro do repositorio acabaria num commit.
    if inside(&secret, root) {
        eprintln!(
            "{} esta dentro do repositorio; use um caminho fora dele",
            secret.display()
        );
        return ExitCode::FAILURE;
    }
    let public = root.join("assets").join("update.pub");
    if public.exists() {
        eprintln!(
            "{} ja existe. Troca-lo faz todo HubFinance instalado recusar atualizacoes.",
            public.display()
        );
        return ExitCode::FAILURE;
    }
    if secret.exists() {
        eprintln!("{} ja existe", secret.display());
        return ExitCode::FAILURE;
    }
    let mut seed = [0u8; 32];
    rand::fill(&mut seed);
    let key = SigningKey::from_bytes(&seed);
    let hex: String = seed.iter().map(|byte| format!("{byte:02x}")).collect();
    if let Err(error) = fs::write(&secret, format!("{hex}\n")) {
        eprintln!("nao deu para gravar {}: {error}", secret.display());
        return ExitCode::FAILURE;
    }
    if let Err(error) = fs::write(&public, key.verifying_key().to_bytes()) {
        eprintln!("nao deu para gravar {}: {error}", public.display());
        return ExitCode::FAILURE;
    }
    println!("Chave publica: {}", public.display());
    println!("Chave privada: {}", secret.display());
    println!("Cadastre-a como o segredo HUB_UPDATE_KEY e guarde uma copia do arquivo.");
    ExitCode::SUCCESS
}

/// Caminho absoluto sem exigir que exista (o arquivo ainda sera criado).
fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Comparacao sem diferenciar maiusculas (Windows) e com `\` igual a `/`.
fn inside(path: &Path, root: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().replace('\\', "/").to_lowercase();
    let root = norm(&absolute(root));
    let path = norm(path);
    path == root || path.starts_with(&format!("{}/", root.trim_end_matches('/')))
}
