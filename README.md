# Meeting Now

App desktop (Tauri 2 + React) que grava reuniões, transcreve localmente com o Whisper e gera o
relatório com o **Claude Code instalado na máquina**, em modo headless (`claude -p`). O uso sai da
sua assinatura do Claude, sem chave de API. Funciona em macOS e Windows.

> Fase 0: este código prova as três partes de risco (áudio do sistema, Whisper em português e o
> relatório pelo `claude -p`). O roteiro de teste está em [Fase 0: o que testar](#fase-0-o-que-testar).

## Como funciona

```
microfone ─┐                       ┌─ voce.wav / outros.wav (opcional)
           ├─ cpal ─ 16 kHz mono ──┤
saída ─────┘  (loopback)           └─ whisper.cpp (pt) ─ segments.jsonl ─ transcript.md ─┐
                                                                                         ├─ claude -p ─ report.json / report.md
tela ── xcap, 1 print a cada 3 s ── só o que mudou ── frames/ + frames/index.md ─────────┘
```

| Pasta | O que tem |
| --- | --- |
| `crates/core` | Sessão em disco, modos de relatório, chamada ao `claude -p`, áudio, filtro de prints. Sem nada nativo; tem os testes. |
| `crates/capture` | Microfone e áudio do sistema (cpal) e prints da tela (xcap). Mesma interface nos dois sistemas. |
| `crates/transcribe` | whisper.cpp (whisper-rs), janelas de 20 s, filtro de silêncio e de "alucinações" do Whisper. |
| `crates/spike` | `meeting-spike`: a fase 0 pelo terminal, sem interface. |
| `src-tauri` | O app: comandos Tauri e a thread de gravação. |
| `src` | A tela em React. |
| `crates/core/modes` | Os prompts de cada modo de relatório. Um modo novo é um `.md` aqui + uma linha em `modes.rs`. |

### Claude Code headless

O app procura o `claude` no PATH e nos lugares comuns de instalação (apps abertos pelo Finder não
herdam o PATH do terminal). Para forçar um caminho, use `MEETING_NOW_CLAUDE=/caminho/do/claude`.

Cada chamada roda dentro da pasta da reunião com:

```
claude -p "<pedido>" --output-format json --tools Read --allowedTools Read \
  --permission-prompts none --strict-mcp-config \
  --json-schema '<schema do relatório>' --append-system-prompt '<regras + modo>'
```

- **Sem `--bare`**: esse modo ignora o login da assinatura e exige `ANTHROPIC_API_KEY`.
- Só a ferramenta `Read`: o Claude lê a transcrição e os prints e não executa nada.
- O relatório volta em `structured_output`, já no formato da tela. A sessão do Claude fica salva e
  o chat "Perguntar sobre a reunião" continua nela com `--resume`.

## Pré-requisitos

Todos: [Rust](https://rustup.rs), Node 20+ com pnpm, CMake, e o
[Claude Code](https://claude.com/claude-code) instalado e logado (rode `claude` uma vez no terminal).

- **macOS 14.6 ou mais novo** (é a versão em que o Core Audio deixa gravar o áudio do sistema).
  Xcode Command Line Tools (`xcode-select --install`) e `brew install cmake`.
- **Windows 10/11**: Visual Studio Build Tools com "Desenvolvimento para desktop com C++", CMake e
  LLVM (`winget install LLVM.LLVM`; o whisper-rs usa o clang para gerar os bindings). Instale o
  Claude Code pelo instalador nativo (`claude.exe`); o `claude.cmd` do npm tem problemas com
  argumentos longos em JSON.

O modelo do Whisper (`ggml-small.bin`, cerca de 460 MB) é baixado do Hugging Face na primeira
gravação.

## Rodando

```bash
pnpm install
pnpm tauri dev                     # o app
pnpm tauri dev --features metal    # Mac com Apple Silicon: Whisper na GPU
```

Fase 0 pelo terminal:

```bash
cargo run -p meeting-spike --release -- devices
cargo run -p meeting-spike --release -- record 60 decisoes "Teste"
cargo run -p meeting-spike --release -- report sessions/<pasta> tecnico
```

Testes (rodam em qualquer sistema, sem microfone nem Claude): `cargo test --workspace --exclude meeting-now`.

## Fase 0: o que testar

Em cada sistema (macOS e Windows):

1. `meeting-spike devices` mostra o Claude Code, o microfone, a saída de áudio e os monitores.
2. `meeting-spike record 60 decisoes` com um vídeo do YouTube tocando e você falando por cima:
   - no fim, "Áudio recebido" mostra os dois lados com pico acima de 0,01;
   - a transcrição separa "Você" (microfone) de "Outros" (o vídeo);
   - a pasta `frames/` tem prints quando a tela muda.
3. Repetir o passo 2 numa call de verdade (Meet, Teams ou Zoom) com fone de ouvido.
4. O relatório sai em `sessions/<pasta>/report.md` em menos de 1 minuto para 1 minuto de reunião.
5. Medir quanto tempo o Whisper `small` leva para 20 s de áudio (deve ser bem menos que 20 s).

Pontos que só dá para saber testando:

- **macOS, áudio do sistema**: o cpal liga o loopback quando a saída padrão *não* tem entrada. Com
  um fone Bluetooth que também é microfone (AirPods), o dispositivo pode ter as duas coisas e o
  "Outros" acabar gravando o microfone. Se acontecer, a próxima etapa é trocar essa faixa para o
  ScreenCaptureKit.
- **macOS, permissões**: no primeiro uso o sistema pede Microfone, Gravação de Tela e Gravação de
  Áudio do Sistema. Pelo terminal, a permissão vai para o app do terminal.
- **Windows**: o loopback do WASAPI grava tudo que sai na saída padrão, inclusive notificações.

## Fase 2 (planejada)

Insights ao vivo: o Jev (TypeSafe AI) olha cada trecho novo da transcrição e decide se vale chamar o
Claude. O cliente vai ser portado do Jottape (`apps/api/src/services/assistant/jev.ts`).
