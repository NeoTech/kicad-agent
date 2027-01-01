# Changes

## 0.5.1

Repaired:

- `export` turned a diode by 180 degrees when the shop's drawing names its pins "-" and "+" (B5819W, C8598): it took "+" for the pad that counts, as on a capacitor.
  `part_add` numbers the pins of such a diode right too.

Better:

- `export` looks once more where the cathode (or plus) of each polar part comes to lie in the shop's drawing, and refuses to write the files when it is the wrong end.

## 0.5.0

Better:

- `export` writes `jlcpcb-places.csv` with the angle and the place as JLCPCB counts them: from its own drawing of each part, and on the back as seen from the back.
  It tells how many parts it turned and moved, and names in `look_at_the_turn` those that a person has to look at. `places.csv` stays that of KiCad.
- `part_add` and `sch_add` read all units of a part with several, such as a quad comparator. They refuse a symbol that has no pin for a pad.
- `part_add` numbers the pins of a diode, LED or polar capacitor as KiCad's footprint does (pin 1 is the cathode or plus). It refuses a given footprint that has
  the pads of the shop with other numbers. `export` names parts of older projects where symbol and footprint contradict each other.
- `sch_add` with `symbol` takes `order`, the LCSC number.
- Output into a closed pipe, such as `kicad-agent tools | head`, ends quietly.

## 0.4.1

Better:

- `pcb_join` keeps the clearance also at the ends of its tracks: they start inside the filled copper, not on its edge.

## 0.4.0

New:

- `pcb_pair` draws two lines that carry one signal side by side, from pad to pad, and evens out their lengths with small curves. Each line can go on alone to a pin that stands apart.
- `pair_impedance` calculates the impedance of a pair from the electric field of its cross-section, with solder mask and the ground copper beside it.
- `pcb_layers` makes a board with four copper layers. The two inner ones each hold one net, and the router joins its pads with one via.

## 0.3.0

New:

- `body_make` draws the 3D body of parts on the board again, with the real height and a kind that looks like the part: plug-in and screw terminals, stacking and plain sockets,
  USB-C, USB-A, HDMI, VGA, network socket, button, DIP switch, slide switch, potentiometer, electrolytic capacitor, diode with its band.
- New parts get these bodies when the name of their footprint is clear.

Better:

- Bodies are real hollow solids, drawn from the drawings of makers. So an exported stack of boards can be checked for collisions in a CAD program.

## 0.2.0

New:

- `pcb_copper` tells for a net in how many pieces its copper is, with its vias and its narrowest track. A clean check of KiCad says nothing about current.
- `pcb_logo` prints an SVG drawing on the board, `pcb_text` also prints on the back.
- `pcb_route` takes `within`: the space where the tracks of these nets may run, for one side of an isolated board.

Better:

- `pcb_route` goes on after the first full result, stops when nothing gets better, and draws shorter tracks with fewer vias.
- It keeps other nets out of small copper areas, so supplies stay wide.
- `pcb_stitch` keeps away from the areas of other nets.
- Set `KICAD_AGENT_TRACE=1` to see the rounds.

Repaired:

- `pcb_join` ran without end when a track stopped exactly at the edge of an area.
- Tracks whose ends lie on each other count as joined, as in KiCad.
- `pictures` loads the bodies of parts that come from the libraries of KiCad, and names those that it could not get.
- `footprint_copy` with `height` also makes a body when KiCad draws the outline as one shape.

## 0.1.0

First release.

- Schematics on several sheets.
- Find parts and their datasheets, and bring symbol, footprint and order number into a project.
- Draw a schematic, connect it, and compare each step with the netlist of KiCad.
- Place, route and widen tracks on two layers, with ground areas that are joined on both sides.
- Run all checks of KiCad, make pictures, and write the files for an order.
- `self-update` installs the newest release.
- Runs with KiCad 10 on the machine, in the container of KiCad, or by itself through Docker.
