# kicad-agent

KiCad 10 for AI agents and scripts: one program, JSON in, JSON out. It finds parts, draws the schematic, places and routes
a two-layer board, runs the checks of KiCad, and writes the files for an order.

It works on the normal files of a KiCad project. You can open the project in KiCad at any time, look, and change it by hand.
Close it there before the next call: while a project is open, `kicad-agent` does not change it.

## Why

An agent that writes KiCad files by itself makes mistakes that are hard to see. So here the program does the exact work, and
the agent decides:

- **Checked after each step.** After a wire is drawn, KiCad reads the netlist. If it is not exactly the wanted net, the
  change is taken back.
- **Real parts.** Symbol, footprint and order number come from one part number. Drawings from two sources are compared.
- **Nothing is lost.** Each change can be taken back with `undo`.
- **No order files from a bad board.** `export` refuses while a check has errors.

## Install

Linux on x86-64. Take `kicad-agent-linux-x86_64` from the
[releases](https://github.com/NeoTech/kicad-agent/releases), or build it with Rust 1.89 or newer:

```sh
cargo install --git https://github.com/NeoTech/kicad-agent
```

Later, `kicad-agent self-update` puts the newest release in the place of the program. It compares the checksum and starts the new
program once before it changes anything.

It needs KiCad 10, in one of three ways:

| Where | What it does |
|---|---|
| KiCad 10 is installed (`kicad-cli` in the `PATH`) | uses it |
| Only Docker | runs `kicad/kicad:10.0.9` for each call. The first call copies the libraries out of the image |
| In the container of KiCad | uses the KiCad beside it; see [`Dockerfile`](Dockerfile) |

## Use

```sh
kicad-agent help                 # all calls in one list
kicad-agent tools                # the same with all fields, as JSON schemas for an agent
kicad-agent NAME '{"...": ...}'  # run one call
kicad-agent self-update          # install the newest release; --check only looks for one
```

An LED with a resistor:

```sh
P='"project":"/work/led"'
kicad-agent project_new '{"dir":"/work/led","name":"led"}'
kicad-agent sch_add     "{$P,\"symbol\":\"Device:R\",\"ref\":\"R1\",\"value\":\"330\",\"footprint\":\"Resistor_SMD:R_0603_1608Metric\"}"
kicad-agent sch_add     "{$P,\"symbol\":\"Device:LED\",\"ref\":\"D1\",\"footprint\":\"LED_SMD:LED_0603_1608Metric\"}"
kicad-agent sch_connect "{$P,\"pins\":[\"R1.2\",\"D1.2\"]}"
kicad-agent sch_check   "{$P}"
```

The last call still names two errors, because R1.1 and D1.1 are open: connect them to a power net with `sch_power`.

Each answer is one line: `{"ok":true,"result":{...}}` or `{"ok":false,"error":"..."}`. An error says what to do and that
nothing changed.

The usual order of a board: `part_search`, `part_add`, `sch_add`, `sch_connect`, `sch_check`, then `pcb_sync`, `pcb_outline`,
`pcb_place`, `pcb_area`, `pcb_route`, `check`, `pictures`, `export`.

`sch_add` takes a shop part as `part`, or a `symbol` of your choice with its `footprint` and, for the order, the LCSC number as `order`.

`export` writes KiCad's own `fab/places.csv` and `fab/jlcpcb-places.csv`. JLCPCB counts the angle and the place of a part from its own drawing of it,
so the second file is made from these drawings. Parts in `look_at_the_turn` had no drawing or one that does not fit: they keep the angle of KiCad.
Look at all parts in the preview of the shop before you order.

A large schematic goes on several sheets: make one with `sch_sheet`, and name it as `sheet` in the other `sch_` calls.
Nets between sheets are power nets, or labels with `"style":"global"`.

## Settings

All are environment variables, and none is needed.

| Name | Meaning |
|---|---|
| `KICAD_CLI` | path of the `kicad-cli` to use |
| `KICAD_AGENT_IMAGE` | other Docker image, default `kicad/kicad:10.0.9` |
| `KICAD_AGENT_SHARE` | folder with the KiCad libraries (`symbols/`, `footprints/`, `template/`) |
| `KICAD_AGENT_CACHE` | downloads and libraries, default `~/.cache/kicad-agent` |
| `KICAD_AGENT_TRACE` | set to `1`: the router tells each round on standard error |
| `MOUSER_API_KEY`, `DIGIKEY_CLIENT_ID`, `DIGIKEY_CLIENT_SECRET` | search there too |

## Limits

- Two copper layers. No length matching and no controlled impedance.
- The checks prove that board and schematic agree and keep the rules. They do not prove that the circuit is right.
  **Compare each part with its datasheet, and have a person look at a board before you order it.**
- Part data comes from public web pages of JLCPCB, LCSC and EasyEDA. They are not made for programs and can change.
  Drawings that are taken from EasyEDA belong to their makers: read their terms before you share a project with them.

This project does not belong to KiCad, JLCPCB, LCSC, EasyEDA, Mouser or DigiKey.

## Licence

[Apache License 2.0](LICENSE)
