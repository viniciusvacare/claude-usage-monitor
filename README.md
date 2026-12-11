# Claude Usage Monitor

Monitor de consumo de tokens do Claude Code para Windows, rodando na bandeja do
sistema. Lê os arquivos de sessão que o próprio Claude Code grava em disco —
nenhuma chamada de rede, nenhuma credencial.

**Stack:** Tauri 2 (Rust) · React 19 + TypeScript + Vite · Tailwind CSS 4 · Recharts

---

## Como funciona

O Claude Code grava cada sessão como um JSONL em:

```
%USERPROFILE%\.claude\projects\<projeto-codificado>\<session-id>.jsonl
```

Cada linha é uma mensagem. As respostas do assistente trazem `message.usage`,
com os quatro contadores que o app soma: `input_tokens`, `output_tokens`,
`cache_creation_input_tokens` e `cache_read_input_tokens`.

O fluxo é todo orientado a eventos:

```
notify (watcher)  →  parser (leitura a partir do offset)  →  aggregator (memória)
                                    ↓                              ↓
                        offsets.json + events.jsonl       tray tooltip + dashboard
```

### Leitura incremental

Cada arquivo tem um offset em bytes persistido em `offsets.json`. A cada
notificação do watcher só os bytes novos são lidos, linha a linha — arquivos de
vários MB nunca são carregados inteiros em memória.

Três detalhes que evitam contagem errada:

- **Linha parcial.** O offset só avança em fronteiras de `\n`. Se o Claude Code
  estiver no meio de um append, a linha incompleta fica de fora e é relida
  inteira no evento seguinte.
- **Truncamento.** Se o arquivo encolheu, a leitura recomeça do zero.
- **Deduplicação.** Cada evento carrega a chave `message.id:requestId`; reler o
  mesmo trecho nunca soma duas vezes.

### Consumo real do plano

A contagem de tokens acima é uma aproximação, e só enxerga o Claude Code. O
consumo **real** — o mesmo que aparece em Configurações → Uso — vem de um
histórico que o app desktop do Claude mantém localmente:

```
%APPDATA%\Claude\plan-usage-history.json
```

```json
{"version":2,"samples":[{"t":1785412741000,"org":"…","u":{"fh":25,"sd":17}}]}
```

* `fh` — percentual da janela de 5h ("Sessão atual")
* `sd` — percentual do limite de 7 dias ("Todos os modelos")
* `xu` — uso extra (overage), quando existe

Não há API nem token envolvidos: é um arquivo local, amostrado a cada ~5 min.
Quando ele está fresco, o percentual lidera o card e o tooltip; se estiver
velho (app desktop fechado) o app volta a mostrar só a contagem de tokens, em
vez de exibir um número desatualizado como se fosse atual.

O formato não é documentado — o parse é todo defensivo e qualquer mudança
degrada para "sem dados do plano", nunca quebra o app.

### Nome do projeto

A identidade estável de um projeto é a pasta codificada
(`D--projetos-claude-usage-monitor`), não o `cwd` da linha — esse acompanha o
diretório atual da sessão e muda quando se roda um comando em outra pasta.
Aceitar o último `cwd` visto renomearia o projeto para o último subdiretório
visitado (`src-tauri` no lugar de `claude-usage-monitor`).

Então o `cwd` só é aceito quando sua codificação bate com a da pasta; se for um
subdiretório, os segmentos do fim são cortados até bater. Projetos genuinamente
aninhados ou com o mesmo nome de folha ganham segmentos extras
(`app/src-tauri`, `alpha/frontend`) até ficarem únicos.

### Histórico entre reinícios

Os offsets sozinhos não bastam: relendo só o conteúdo novo, o histórico se
perderia a cada reinício. Por isso os eventos já normalizados vão para um cache
append-only (`events.jsonl`, ~140 bytes por resposta), recarregado na inicialização.
A retenção padrão é de **90 dias** — o que passa disso é podado e o cache é
reescrito compactado.

Ambos os arquivos ficam em:

```
%APPDATA%\com.vinic.claude-usage-monitor\
```

### A janela de 5 horas

O Claude Code opera em janelas rolantes de 5h, mas não grava quando cada uma
abriu — o app reconstrói a partir dos timestamps:

- o início da janela é o **horário exato** da primeira atividade do bloco;
- uma nova janela começa quando o evento passa das 5h da janela atual **ou**
  quando houve mais de 5h de silêncio desde o último evento.

O início **não** é arredondado para a hora cheia. Várias ferramentas de linha de
comando arredondam, mas o painel de limites do próprio Claude mostra resets fora
da hora cheia (uma janela aberta às 08:25 reseta às 13:25, não às 13:00).
Arredondar encurtava a janela em até 59 minutos e fazia o app anunciar um reset
que ainda não tinha acontecido.

O card mostra o tempo decorrido da janela, não um percentual de cota: o Claude
Code não expõe um teto de tokens, então qualquer barra de "quanto falta" seria
chute.

---

## Rodando

Pré-requisitos: Node 18+, Rust (rustup) e o workload **Desktop development with
C++** do Visual Studio Build Tools.

```bash
npm install
```

Desenvolvimento (hot reload no frontend, recompila o Rust quando muda):

```bash
npm run tauri dev
```

Testes do backend:

```bash
cd src-tauri && cargo test
```

Build de release:

```bash
npm run tauri build
```

Saída em `src-tauri/target/release/`:

- `claude-usage-monitor.exe` — binário standalone, roda direto
- `bundle/nsis/*-setup.exe` — instalador (modo per-user, sem exigir admin)

---

## Uso

O app abre o dashboard na primeira execução e depois vive na bandeja.

| Ação | Resultado |
|---|---|
| Clique esquerdo no ícone | Abre o dashboard |
| Clique direito | Menu: Abrir dashboard · Reprocessar tudo · Sair |
| Fechar a janela | Esconde para a bandeja (não encerra) |
| Abrir o app | A janela sobe maximizada |
| Passar o mouse no ícone | Tokens da janela atual + tempo até o reset |

O tooltip é redesenhado a cada 30s para a contagem regressiva andar mesmo sem
atividade nova.

**Iniciar com o Windows** — toggle no dashboard, via `tauri-plugin-autostart`.
Quando o Windows inicia o app, ele sobe com `--tray` e a janela fica escondida.

**Reprocessar tudo** — descarta offsets e cache e relê todos os JSONL do zero.
Use se desconfiar que o estado local dessincronizou.

---

## Estrutura

```
src-tauri/src/
├── main.rs         # entrypoint
├── lib.rs          # tray, comandos Tauri, autostart, bootstrap
├── parser.rs       # JSONL → UsageEvent, leitura por offset, descoberta de arquivos
├── aggregator.rs   # rollups por sessão/projeto/dia + janela de 5h
├── store.rs        # offsets.json + cache events.jsonl
└── watcher.rs      # Tracker (estado) + thread do notify

src/
├── App.tsx
├── components/
│   ├── UsageCard.tsx       # janela atual + contagem regressiva
│   ├── TokenBreakdown.tsx  # quebra por tipo de token
│   ├── DailyChart.tsx      # barras empilhadas por dia (Recharts)
│   ├── ProjectTable.tsx    # tabela por projeto, ordenável
│   ├── SessionList.tsx     # sessões recentes
│   └── SettingsBar.tsx     # intervalo, autostart, reprocessar
├── hooks/useUsageData.ts   # invoke + listener de `usage-updated`
└── lib/                    # tipos espelhados do Rust + formatação pt-BR
```

### Comandos Tauri

| Comando | Retorno |
|---|---|
| `get_dashboard(rangeDays)` | janela atual, série diária, projetos, sessões, totais |
| `get_window()` | só a janela de 5h |
| `get_app_info()` | versão, diretórios, arquivos rastreados, estado do autostart |
| `get_autostart()` / `set_autostart(enabled)` | toggle de inicialização |
| `rescan()` | reprocessamento completo |

O backend emite `usage-updated` quando entram tokens novos; o frontend só escuta
— não há polling.

---

## Notas de implementação

**CPU em idle.** A thread do watcher fica bloqueada em `recv_timeout`. O timeout
de 5 min existe como rede de segurança para eventos perdidos (rename, share de
rede, sessão RDP) e custa quase nada, já que só relê bytes novos. O debounce de
750ms agrupa a rajada de writes de uma mesma resposta.

**Cores do gráfico.** Os quatro tipos de token usam uma paleta categórica
validada para separação em daltonismo (ΔE ≥ 8 em pares adjacentes) e contraste
contra a superfície, com passos próprios para tema claro e escuro. Cada série
sempre aparece com rótulo e número — a cor nunca carrega a informação sozinha.

**Instância única.** Uma segunda execução traz a janela existente para frente em
vez de criar outro ícone na bandeja.

**O que não é contabilizado.** Linhas sem `message.usage` (mensagens do usuário,
resumos) e respostas sintéticas com os quatro contadores zerados — erros de
autenticação, "No response requested".

---

## Limitações conhecidas

- Os totais são **tokens brutos**, não custo em dólar. Cache read custa uma
  fração do input, então o total bruto superestima bastante o gasto real; a
  quebra por tipo existe justamente para isso ficar visível.
- O percentual do plano depende do **app desktop do Claude** estar aberto para
  atualizar o arquivo. Só com a CLI, o dashboard cai para a contagem de tokens.
- A janela de 5h é inferida dos timestamps, não lida do servidor. Se o Claude
  Code mudar a política de janelas, a heurística precisa acompanhar.
- O início da janela é o horário da primeira **resposta** do bloco, e só
  respostas carregam consumo. O prompt que abriu a janela vem alguns segundos
  antes, então o reset mostrado pode ficar um pouco atrasado em relação ao
  painel do Claude — na ordem de segundos, não de minutos.
- Sessões com mais de 90 dias somem do histórico (constante `RETENTION_DAYS`
  em `aggregator.rs`).

---

## Contribuindo

Encontrou um bug ou tem uma ideia? Abra uma [issue](https://github.com/viniciusvacare/claude-usage-monitor/issues).
Para mandar código, crie uma branch a partir da `main`, rode `cd src-tauri && cargo test`
e `npm run build` antes de abrir o PR, e descreva no PR o que mudou e como testou.
