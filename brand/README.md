# Identidade visual

A marca é a janela de 5 horas desenhada como o app a calcula: o arco preenchido
é o decorrido, repartido nos quatro tipos de token; o trecho cinza é o que
falta; o traço radial é a origem — e cai **fora de um ponto cardinal**, porque o
início da janela é o horário exato da primeira atividade, nunca arredondado para
a hora cheia.

## Arquivos

| Arquivo | Uso |
|---|---|
| `mark.svg` | marca segmentada, fundo claro |
| `mark-dark.svg` | marca segmentada, fundo escuro |
| `mark-mono.svg` | variante de uma cor, herda `currentColor` |
| `render.cjs` | rasteriza os PNG, sem dependências |

Os tokens de cor em produção vivem em `src/index.css` — esta pasta guarda os
fontes da marca, não uma segunda cópia da paleta.

## Regenerando os ícones

```bash
node brand/render.cjs
npm run tauri icon brand/icon-1024.png
cp brand/tray-32.png src-tauri/icons/tray.png
```

O `tauri icon` também gera `icons/android/` e `icons/ios/`, que não servem para
um app só de Windows — podem ser apagados.

Os PNG gerados (`icon-1024.png`, `tray-32.png`, `tray-64.png`) são derivados;
só `render.cjs` precisa ser editado.

## Duas marcas, um sistema

Acima de 32px vale a segmentada. Abaixo, os quatro segmentos empastam e entra a
mono.

A variante da bandeja é de uma cor só, em **Sinal** (`#3987e5`) — não preta nem
branca. O Windows não tem ícone *template* como o macOS: o ícone é fixo e
precisa sobreviver às duas barras de tarefas. Um azul de meio-tom passa nas
duas; preto some na escura e branco some na clara.

Pelo mesmo motivo o ícone do app vai sobre um ladrilho de papel `#f9f9f7`, e não
sobre fundo transparente: o índice de origem é tinta, e sem o ladrilho
desapareceria em qualquer superfície escura do sistema.

## Limites

- Não girar a marca para o índice cair numa hora cheia — a posição fora do
  cardinal é o argumento.
- Não fechar o arco: o trecho cinza é informação.
- Não usar a série 2 (laranja) como acento de interface. É cor de dado, e
  laranja no papel de marca sugere vínculo com a identidade da Anthropic.
- Não aplicar o logotipo da Anthropic ou do Claude. Esta é uma ferramenta de
  comunidade, não um produto oficial — por isso "Claude" fica no kicker e
  "Usage Monitor" é quem assina.
- Não preencher o miolo do arco: o vazio central é o que mantém a leitura em
  16px.
