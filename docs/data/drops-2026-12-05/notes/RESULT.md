# Esperas `Ask::Value` del lane: resultado según PLAN.md §5 (con el caso E)

Material usado:
- Corrida diag con `VICTORY_QUEUE_STATS=1 VICTORY_TIMELINE_CLOCK=1 VICTORY_TIMELINE_SAMPLE=0`.
- Log `/tmp/game-run-tl.log`, del que salen 226 líneas de `stats: second` y `lane_stood`.
- 34 capturas `tl/tl.<s>.{lane.tsv,json,txt}`.
- `/tmp/opencode/why/sched.txt`, muestreado cada 100 ms.
- Exe y PDB de esta misma corrida (`/tmp/opencode/why/bin`), para poner nombres a las direcciones.

Los scripts están en `analysis/`. No edité repos ni compilé.

Convención: **[M]** es medido; **[I]** es inferido.

---

## 1. Qué se tomó como lento y fluido, y el control de validez

**Ubicación de cada captura [M].** El instante real es la línea "the timeline begins". El t=0 del `lane.tsv` es el primer `Frame`, que se registra en ese mismo present. Cada captura se ubicó en los segundos de `stats:` que solapa y se ponderó por solape (`analysis/ctrl3.py`).

**Grupos [M].**
- **Lentos (fps<20):** solo 2 de las 34 capturas cayeron ahí.
  - `tl.105`: 114,7 s, 10,6 fps.
  - `tl.110`: 123,5 s, 13,7 fps.
  - En total son 8 frames y 12 paradas con cabeza de valor.
- **Fluidos:** 30 capturas con fps≥20 y ≥1000 draws (120 frames, 190 paradas).
- `tl.175` quedó fuera porque solapa una carga (draws bajos).

**Control §5.1** (suma de `Stand` con cabeza de valor por frame capturado contra el `value_ms` de los mismos segundos) [M]:

| | frames | timeline ms/frame | `value_ms` | cociente |
|---|---:|---:|---:|---:|
| Lentos | 8 | 16,47 | 17,79 | **0,93** |
| Fluidos | 120 | 2,84 | 3,00 | **0,95** |

**El control pasa (±20 %).** Dos salvedades:
- **Dispersión por captura [M].** Captura por captura el cociente va de 0,0 a 3,3. Cada ventana dura 0,05–0,5 s y la estadística es de 1 s. Solo se sostiene en agregado.
- **Primer intervalo de cada captura [M].** En la mayoría de las capturas dura ~0,1 ms. Lo distorsiona la preparación de la captura (un present que se bloquea al armar sellos y buffers). Si se descarta ese intervalo, el cociente queda en 1,19 (lentos) y **1,22 (fluidos, apenas fuera)**. La clasificación de §2 no cambia de conclusión con esa variante.

---

## 2. Clasificación por caso (ms por frame)

Las uniones se hicieron como en §5.1:
- **Escritor W:** el `Value` que liberó la espera trae el fence del envío que la cumplió. En el 100 % de las paradas fue un envío en vuelo (`how=1`). No hubo escritores de CPU ni sin encontrar.
- **Entradas de W:** el `Go` que encierra el `Writes` de ese fence.
- **`q`/`u`:** los `Queued` "queued" y "unfolded" de esas entradas.
- **Envío y GPU:** `Sent` dentro del `Go`, con sus sellos.

**Orden §5.2 literal: A → B → C → D → E [M]:**

| Caso | Lentos ms/f (paradas) | Fluidos ms/f (paradas) |
|---|---:|---:|
| A: GPU con trabajo propio delante | 0,00 (0) | 0,00 (0) |
| **B1: escritor en el lane sin traducir (nuestro)** | **13,05 (9)** | **2,33 (133)** |
| B2–B5 | 0,00 | 0,00 |
| C: juntamos demasiado | 3,43 (3) | 0,13 (3) |
| D1 / D2 / D3 | 0,00 | 0,01 / 0,01 / 0,01 (4/3/4) |
| E: el título entrega tarde | 0,00 (0) | 0,36 (43) |
| No clasificable | 0,00 | 0,00 |
| **Total** | **16,47** | **2,84** |

**Defecto del §5 que escribí.** C (y B4) miran la preparación del envío de W (`g→s0`), que ocurre **después** de que termina la parada. La parada termina cuando sale algo, y `g ≥ t1` siempre. Por eso las 3 paradas "C" de los lentos son, por tiempo, otra cosa: el título entregó a W 0,3–2 ms después de empezada la parada y W tardó ~20–58 ms más en traducirse. Las variantes:

| Variante | Lentos | Fluidos |
|---|---|---|
| E antes que C | B1 13,05; E 3,43; C 0 | B1 2,33; E 0,49 |
| Entrada de W = la primera de su `Go` (no la última) | B1 16,26; C 0,21 | B1 2,66; E 0,16 |
| Sin el primer intervalo de la captura | B1 17,40; C 2,59 | B1 2,97; E 0,48; C 0,18 |

**Reparto del tiempo de cada parada, fuera de §5 [M]:**

| Tramo | Lentos ms/f | Fluidos ms/f |
|---|---:|---:|
| Antes de que la primera entrada de W entre al lane (título) | 0,39 | 0,19 |
| W en el lane, sin desplegar (traducción) | **16,08** | **2,68** |
| Después de desplegado W | 0,00 | 0,00 |

Lo mismo medido sobre el escritor en cada grupo [M]:

| | Lentos | Fluidos |
|---|---|---|
| Del envío del título a la traducción terminada (`u−q`) | mediana 58 ms, p90 69, máx 78 | mediana 3,3 ms, p90 16 |
| GPU ocupada durante las paradas | 19 % | 81 % |
| Preparación de W después (`g→s0`) | mediana 31 ms, máx 108 | mediana 0,7 ms |

**Bloqueo por cabeza de línea (B2): descartado [M].** En todas las paradas lentas, las entradas anteriores de la cola de W ya habían salido antes de que empezara la parada (`analysis/hol.py`). W era la cabeza de su cola y no salía porque su `Ask::Lists` no estaba cumplido. Es decir, la traducción no había terminado.

**Hilo del título que envía (708) durante las paradas [M]** (JSON del timeline):
- 93–96 % del tiempo esperando, despertado por **otros hilos del título**.
- 0 % despertado por el relay o la placa.
- 2–6 % en código nuestro.

Por eso nunca se cumple A, ni D3 en cantidad.

### Qué traba la traducción en los lentos [M]

En las 4 paradas largas de los lentos, W sale justo cuando termina **una sola llamada de lista** en un hilo traductor (`victory-list-N`, span "a long list call"):

| Parada | Llamada | W desplegado |
|---|---|---|
| tl.105 @252,8 | `victory-list-5`, 252,3 → 274,1 (21,8 ms) | 275,8 |
| tl.105 @347,3 | `victory-list-6`, 297,3 → 385,0 (87,7 ms) | 385,1 |
| tl.110 @148–177 | `victory-list-9`, 147,0 → 202,5 (55,5 ms) | 208,6 |
| tl.110 @255–297 | `victory-list-10`, 226,3 → 301,0 (74,7 ms) | 301,0 |

Mientras tanto, los otros 11 traductores están quietos. En la ventana de la tercera parada están esperando en su condvar.

- **Qué hace el traductor por dentro [M].** Dentro de la llamada de 55,5 ms de `victory-list-9` hay solo ~8 ms en esperas registradas:
  - el RwLock de `inplace::views` (`inplace.rs:251`, vía `texture_stamp`);
  - el RwLock de `watch::guards_shared` (`watch.rs:2036`), una espera de 6,4 ms.
- **CPU según `sched.txt` [M]**, en ventanas de 100–200 ms que contienen cada llamada:

  | Hilo | Corrió | Runqueue |
  |---|---:|---:|
  | `victory-list-5` | 21,5 ms (la llamada dura 21,8) | 0,3 ms |
  | `victory-list-9` | 46,9 ms | 26 ms |
  | `victory-list-4` | 111 ms | 18 ms |

  Son llamadas que **corren en CPU**, no que duermen.
- **Sitio de la llamada [M].** En estas dos capturas, los sitios de "long list call" del `.txt` son:
  - `list::state::dispatch` (`list.rs:1993`, vía `thin::run_plain`): 74–83 ms/frame en 20–24 llamadas;
  - `list::execute_indirect` (`list.rs:2185`): 38–58 ms/frame.

  En fluidos (tl.200) son 6 y 17 ms/frame. **No se puede atribuir cada llamada larga a un sitio**, porque el JSON no trae la pila por span.
- **[I]** Qué hace la traducción de un `Dispatch` o `ExecuteIndirect` durante 20–90 ms de CPU no está medido. El muestreador solo toma hilos del título y además estaba apagado.

---

## 3. Caso E y `sched.txt`

- **Medido:** E suma 0 ms/f en lentos con orden literal y 3,43 ms/f si se pone E antes que C. En fluidos, 0,36–0,49 ms/f.
- **Alineación [M].** Por UTC se puede alinear, pero solo con resolución de 100 ms, y las ventanas E duran 0,03–13 ms.
- **Hilos del título [M].** Todos se llaman `title-main` (57 tids) en `sched.txt`, así que no se pueden mapear a los tids Windows del timeline. Solo hay agregado de los `title-main`:

  | | Núcleos en CPU | Runqueue (en núcleos) | Estados |
  |---|---:|---:|---|
  | Muestras que caen en ventanas E | 4,7 | 3,1 | 73 % `S:ntsync_schedule`, 14 % `R` |
  | Promedio en juego | 4,3 | 3,1 | 76 % `S:ntsync_schedule`, 10 % `R` |

  No distingue nada.
- **Lo que sí es medido** viene del timeline: en las ventanas E, el hilo que envía (708) espera a otros hilos del título (91–95 %) y no a nosotros ni a la placa.
- **[I]** Que la CPU esté saturada (~3 núcleos de runqueue de los hilos del título en promedio) es compatible con que el título tarde. Eso no está atribuido.

---

## 4. Tres paradas largas

Los tiempos están en ms desde el primer frame de cada captura.

**Ejemplo 1 — tl.105 (10,6 fps), 21:44:05.678 UTC, parada 347,29 → 385,07 (37,8 ms), B1.**
- Espera de valor en `0x94757fae8`, referencia `0x700b`. GPU ocupada 0 % durante la parada.
- Salió la entrada 236811, que es la primera Lists de W.
- **W** es el envío con fence 119251: 9 entradas, 5 partes, 45 listas.

| Paso | Tiempo |
|---|---|
| El título envía las entradas de W | 306,82 – 312,67 (40,5–34,6 ms **antes** de la parada) |
| W desplegado (traducción terminada) | 385,13 |
| Llamada que lo trababa | `victory-list-6`, 297,3 → 385,0 (87,7 ms) |
| El lane empieza W (`g`) | 385,61 |
| Envío (`s0`/`s1`) | 413,26 / 413,30 (27,7 ms de preparación) |
| GPU | 413,73 → 426,43 |
| `Value` cumplido por el fence 119251 | 413,38 |

**Ejemplo 2 — tl.110 (13,7 fps), 21:44:14.390 UTC, parada 177,04 → 208,49 (31,5 ms), B1.**
- Misma dirección, referencia `0x7076`. GPU ocupada 0 %.
- Salió la entrada 241519 (la primera de W).
- **W** es el fence 121014: 7 entradas, 4 partes, 42 listas.

| Paso | Tiempo |
|---|---|
| Entradas de W en el lane | 150,29 – 155,50 |
| Llamada que lo trababa | `victory-list-9`, 147,0 → 202,5 (55,5 ms) |
| W desplegado | 208,57 |
| El lane empieza W (`g`) | 209,09 |
| Envío (`s0`/`s1`) | 240,15 / 240,90 (31 ms de preparación) |
| GPU | 240,59 → 250,44 |

- Sobre la misma espera hubo antes otras 4 paradas: @148,3 (1,7 ms), @150,0 (5,5 ms), @155,5 y @156,4. Las cortaron los `Map` del título.
- Hilo 708: 100 % esperando a otros hilos del título.

**Ejemplo 3 — tl.105, 21:44:05.584 UTC, parada 252,77 → 272,99 (20,2 ms).** Literal **C**; con E antes que C, **E**.
- Referencia `0x700a`. GPU ocupada 0 %.
- **W** es el fence 119234: 9 entradas, 5 partes, 44 listas.

| Paso | Tiempo |
|---|---|
| Entradas de W en el lane | 253,92 – 263,19 (1,2–10,4 ms **después** de empezada la parada) |
| Fin de la parada | Sale un `Map` del título (entrada 236798, encolado 272,98) |
| Llamada que lo trababa | `victory-list-5`, 252,3 → 274,1 |
| W desplegado | 275,79 |
| El lane empieza W (`g`) | 276,06 |
| Envío (`s0`/`s1`) | 286,72 / 286,77 |
| GPU | 306,50 → 312,96 |

- Después del envío, la placa **ociosa** tardó 19,7 ms en empezar W. Es un patrón de tipo D2 (driver o vkd3d), pero ocurre después de la parada, así que no cuenta para ella.

---

## 5. Conclusión según §5.3

**Causa principal: B1, la traducción de las listas del envío que escribe el valor (trabajo nuestro).** Cumple la regla [M]:
- En los lentos, B1 suma 13,05 de 16,47 ms/f (**79 %**).
- La diferencia lento − fluido de B1 (10,72 ms/f) explica:
  - el **79 %** de la diferencia en el timeline (13,63);
  - el **72 %** de la diferencia de `value_ms` (17,79 − 3,00).
- Con las tres variantes sigue siendo B1: 13,05, 16,26 y 17,40 ms/f.

**Lo que el dato descarta para estas paradas [M]:**
- **A:** el título nunca esperaba a la placa ni al relay.
- **Que el lane vacíe la GPU.**
- **Bloqueo por cabeza de línea.**
- **Un título que entrega tarde como causa dominante:** antes de que W entre al lane hay 0,39 ms/f.
- **Corrección a PLAN §0.3 y a `docs/drops-2026-12-04.md:19-22`:** en los segundos lentos medidos, el lane no espera al título ni a la placa. Espera a **nuestra traducción del envío escritor**, que el título ya había entregado 20–65 ms antes. La traba es una sola llamada de lista que tarda 22–88 ms en un traductor, corriendo en CPU, mientras los demás traductores están ociosos.

**¿Se turnan? (§5.3) [M]:**
- Placa ociosa: 69 % (tl.105) y 80 % (tl.110) del frame. Supera el 30 % que pide la regla.
- Durante las paradas lentas la placa está ociosa el 81 % del tiempo.
- Cuánto de la cadena del tiempo ocioso pasa por el lane:
  - tl.110: 46 % (`submit: …`, `the line: …`), más un 13 % en "a long list call";
  - tl.105: solo 9 %. El resto está repartido entre refrescos de texturas, `victory-wide-2`, manejo de fallos de escritura y hilos del título.
- **Turnarse con el lane:** confirmado en tl.110, no en tl.105.
- **[I]** Hay un segundo bloque que no es `value_ms`: después de la traducción, preparar W toma 31 ms de mediana (hasta 108 ms) con la placa ociosa. Coincide con el `worked_send_ms` alto de esos segundos.

**Límites [M]:**
- Solo hay 2 capturas lentas: 8 frames y 12 paradas, todas sobre una misma dirección (`0x94757fae8`).
- El control solo vale en agregado y queda al límite si se quita el primer intervalo.
- La entrada exacta de W dentro de un `Go` juntado es ambigua: pasa en el 100 % de las paradas lentas y en el 93 % del tiempo de las fluidas. Por eso están las variantes.
- No queda tiempo sin clasificar. Para eso hizo falta el JSON además de `lane.tsv`: las esperas y spans de los hilos del título y de los traductores no están en `lane.tsv`.

**Siguiente medición [I]:** saber qué hace una llamada `dispatch`/`execute_indirect` de 20–90 ms en `thin`. Opciones:
- muestrear también los hilos `victory-list-*`;
- agregar spans dentro de `list::state::dispatch` y `execute_indirect`.
