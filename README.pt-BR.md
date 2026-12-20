# Obtainer

[English](README.md)

Mantém apps portáteis do Windows atualizados a partir das páginas de release, como o [Obtainium](https://obtainium.imranr.dev/) faz no Android. Cole o link do repositório; o Obtainer procura releases novos, baixa a versão para Windows e atualiza a pasta do app.

> Inspirado no [Obtainium](https://github.com/ImranR98/Obtainium). O Obtainer é um projeto independente, sem relação com o projeto original do Obtainium nem com seus autores.

<p align="center">
  <img src="docs/screenshot.png" alt="Janela do Obtainer" width="820">
</p>

## Recursos

- Fontes: **GitHub**, **GitLab** e **Gitea/Forgejo** (qualquer outro host, ex.: Codeberg, git.eden-emu.dev, git.ryujinx.app).
- Escolhe o arquivo para Windows sozinho (`.zip`, `.7z` ou `.exe`; prefere x64, ignora Linux/macOS/ARM, instaladores e símbolos de debug). Um filtro regex muda a escolha.
- Mostra o release **estável** e, quando mais novo, o **pré-lançamento** lado a lado. O pré-lançamento instala numa pasta separada ao lado, ex.: `PCSX2 (pre-release v2.9.243)`, sem mexer no estável.
- Atualiza no lugar: arquivos do usuário (saves, configurações) ficam; app em execução é detectado e nada é sobrescrito.
- Pastas salvas: apps novos vão para `<pasta>\<nome>`, ou escolha uma pasta só para aquele app.
- Um `.exe` só, sem instalador, sem runtime.

## Uso

1. Baixe o `Obtainer.exe` do [último release](../../releases/latest) e execute.
2. **Adicionar app**: cole o link do repositório (ex.: `https://github.com/PCSX2/pcsx2`), escolha a pasta e clique em **Adicionar**.
3. **Instalar / Atualizar** instala o estável; a coluna **Pré-lançamento** instala o pré-lançamento.
4. **Editar** muda nome, filtro, executável, pasta ou marca como atualizado um app que você já tem.

Interface em inglês (padrão), espanhol ou português (Brasil): **Settings → Language / Idioma**. Os nomes de botões acima são da interface em português.

### Limite da API do GitHub

Sem token o GitHub permite 60 consultas por hora. Crie um [token fine-grained](https://github.com/settings/personal-access-tokens/new) com **Public repositories (read-only)** e nenhuma permissão, e cole em **Configurações → Token do GitHub** (5000 consultas por hora).

A lista de apps e o token ficam em `%APPDATA%\Obtainer\config.json`.

## Compilar

```powershell
cargo build --release
```

Builds locais usam o toolchain `stable-x86_64-pc-windows-gnullvm` (ver `rust-toolchain.toml`), que precisa do [llvm-mingw](https://github.com/mstorsjo/llvm-mingw) no `PATH`. Com o Visual Studio Build Tools instalado, use MSVC: `cargo +stable-x86_64-pc-windows-msvc build --release`.

Testes: `cargo test`. Testes de rede contra serviços reais: `cargo test -- --ignored`.

Todo push no `master` compila no GitHub Actions e publica um release novo.
