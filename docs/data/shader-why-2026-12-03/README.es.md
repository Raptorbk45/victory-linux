# Qué son las instrucciones de más del código final y qué parte del traductor las genera

Análisis del 2026-12-03 sobre los listados finales de ACO de la medición del mismo día
(`docs/shader-cost-2026-12-03.md`, repo `victory-xmem`, rama `port-razda`, commit `62d922f`).
Solo lectura: no se compiló, no se tocó el repo ni `local/`, no se lanzó el juego. Se corrió
`victory.exe shader-info --disasm` con wine (solo lee los archivos dados) sobre copias de los
contenedores en `/tmp/opencode/isa-why/in/`; no quedó ningún proceso de wine propio.

Marcas: **[medido]** = conteo sobre los listados o el desensamblado; **[leído]** = en el código,
con archivo:línea (`lower.rs` es `crates/victory-shader/src/emit/lower.rs`); **[inferido]** = deducción
no verificada.

## Resumen

1. **La mitad del excedente es la maquinaria de vistas del traductor** (modo `records`): por cada
   buffer que la consola toma con un `s_load_dwordx4` de su V#, el código final hace ~30–45
   instrucciones escalares: leer el registro (`record_load`), decodificar su tipo, leer la fila
   de la tabla, armar la dirección de 40 bits, elegir uno de 64 bloques de 2 GiB, cargar el
   descriptor de ese bloque del heap (`record_range` + `address_view`, `lower.rs:11965-12158`),
   y además **un chequeo de límites por acceso** (`at()`, `lower.rs:12173-12187`), que en las
   cargas escalares de constantes se hace **dword por dword** (`smem`, `lower.rs:10030-10053`).
   Categorías A+B+C: 30–45 % del código final de los mesh/pixel shaders, 23–30 % de los compute
   [medido]. En SALU: 128 k de los 356 k SALU finales de los 72 objetivos son A+B [medido].
2. **`v_readlane`/`v_writelane` son todos derrames de SGPR de ACO**, no operaciones de carril del
   juego ni del traductor: en los 193 shaders medibles, `v_writelane` = "Spilled SGPRs" exacto
   [medido]. Están en shaders con >106 SGPR vivos (rt_vbuffer, IrradianceCache, terreno, pixel
   de luces). De lo derramado, ~31 % sale de la maquinaria de vistas, 21 % de constantes, 35 %
   de valores del shader [medido].
3. **`s_delay_alu` (13,4 %)** es proporcional a lo demás (cadenas SALU dependientes); baja sola si
   baja lo anterior. **Copias (5,8 %)**: RA y ~1 % copias de SCC a SGPR por los `select` de la
   maquinaria [medido].
4. **El trabajo propio del shader casi no crece**: VALU de valor (categoría F) 273.603 contra
   258.887 VALU de consola (×1,06) en los 72 objetivos [medido]. El ×1,9 de VALU es casi todo
   derrames (145 k lanes) y chequeos de límites.
5. **Tamaño de onda: el host usa siempre el de la consola** (wave64 → wave64, wave32 → wave32) en
   los 192 shaders con EXEC en el listado [medido]: no explica nada del ×5,3.
6. **`b538852f58c99307` no es un error del censo**: su programa de consola tiene de verdad
   ~85 k instrucciones (una búsqueda de vecinos desenrollada en 3.281 hojas); el traductor emite
   88.713 sin limpieza y la pasada `DEAD` le quita el 88 % de las cargas. Si eso es correcto o una
   pérdida de dependencia del traductor no se pudo determinar (ver §8).
7. PR 257 ahorraría 0–1,7 % en estos shaders (0,49 % en los 72) [medido el patrón]; PR 166, ~0
   aquí [medido: ninguna búsqueda repetida en bloques dominados].

## 1. Método

- **Listados**: `runs/isa-compare/raw-asm/<índice>_<clave>.log` ("After lowering to hw instructions"
  de ACO), bloque de la etapa entre `at N` y `made N`.
- **Consola**: `victory.exe shader-info --disasm` sobre `runs/shader-save/<hash>.<etapa>.cdxil`
  (`scripts/disasm.sh`). Cuenta todo lo decodificado (el censo cuenta lo alcanzable: 534 vs 505 en
  `68104244`, etc.).
- **DXIL**: no hay desensamblador que lea esta bitcode (el `llvm-dis` del sistema la rechaza; no hay
  `dxc.exe`, solo la DLL). Se da su estructura con el censo del traductor
  (`runs/alu-data/opt63_after_origin.tsv` y `opt0.tsv`), en la cabecera de cada `shaders/<hash>.txt`.
- **Clasificación** (`scripts/aco.py`, `scripts/classify2.py`): se arma el grafo de flujo de datos
  del listado con los ids SSA de ACO (y, donde el id se perdió en una copia paralela o un vector,
  con el registro físico en ese punto; los derrames se unen `v_writelane`→`v_readlane` por VGPR y
  carril). Cada instrucción se clasifica por **a qué alimenta**: operando de descriptor de un
  acceso a memoria (`desc`), dirección/offset (`addr`), EXEC/condición de salto (`ctl`) o valor
  (`val`). Con eso y patrones de mnemónico:

  | cat. | qué es |
  |---|---|
  | A | búsqueda de la vista: lo que solo alimenta descriptores, más las cargas `s_buffer_load_dwordx4`/`s_load_dwordx4/x8` de registros, tabla, lugares y heap, y lo que se calcula de ellas sin ser valor (base, longitud) |
  | B | chequeo de límites por acceso: `s_cselect`/`v_cndmask` a `-16` (0xFFFFFFF0) o a 0 condicionados por comparaciones contra la longitud, sus comparaciones y sumas |
  | C | cargas escalares de datos (constantes) |
  | D | memoria vectorial, LDS, export |
  | E | aritmética de direcciones que no viene de la maquinaria (la del propio shader) |
  | F | valor: el trabajo del shader (VALU/SALU que alimenta resultados) |
  | G | control: saltos, escrituras de EXEC, condiciones |
  | H | copias sin SSA (RA/phi) y copias de SCC |
  | I | `v_writelane`/`v_readlane` de derrame |
  | J | `s_delay_alu` |
  | K | `s_waitcnt*`, `s_clause`, `s_nop`, prefetch |

- **Verificación**: sobre los 72 objetivos que se pueden atribuir (falta `VS_TiledLighting`, VS+GS
  fundidos), el total clasificado es 1.125.750 contra 1.125.800 de RADV; SALU (sin esperas, SMEM ni
  saltos) 355.920 contra 356.134 de RADV [medido]. Las categorías son heurísticas: el límite A/E y
  B/F es aproximado (±5 % del total según lo visto a mano en los listados).

## 2. Shaders elegidos

| hash | etapa | nombre | familia | eventos | pipeline | consola (censo) | final |
|---|---|---|---|---:|---|---:|---:|
| `68104244ed09848e` | mesh | MS_VS_TransformD_c5fd36bb | geom_mesh | 234 | 69638 | 505 | 2115 |
| `172b41131a67e744` | mesh | MS_VS_Transform_4dbafe93 | geom_mesh | 97 | 63632 | 579 | 2347 |
| `9b71eab7691c71b8` | mesh | MS_VS_CascadeShadows_drawTexture_65459485 | shadows | 749 | 71547 | 382 | 1217 |
| `a1d865bdfb3559eb` | compute | CS_PedStandardSkinning_3_15f19d85 | characters_cs | 9 | 696 | 4053 | 9380 |
| `8f127118e842fa35` | pixel | PS_DeferredTextured_c5fd36bb (el pixel de `68104244`) | geom_mesh | – | 69638 | 724 | 2792 |
| `071749f385c35640` | compute | CS_RaytracingResolve_c2566347 (el rt más chico, por los derrames) | rt_vbuffer | 36 | 1907 | 3572 | 13263 |

Lado a lado, anotados: `shaders/<hash>.txt` (cabecera con los conteos; §1 consola con grupo por
instrucción; §2 final con categoría, a qué alimenta y bloque, instrucción por instrucción).

## 3. Clasificación del código final

### Por shader [medido]

| categoría | 68104244 mesh | 172b4113 mesh | 9b71eab7 sombras | a1d865bd ped CS | 8f127118 pixel | 071749f3 rt CS | promedio % |
|---|---|---|---|---|---|---|---:|
| A vista: búsqueda | 575 (27,2 %) | 512 (21,8 %) | 465 (38,2 %) | 1226 (13,1 %) | 762 (27,3 %) | 2920 (22,0 %) | 24,9 |
| B vista: límites por acceso | 203 (9,6 %) | 155 (6,6 %) | 64 (5,3 %) | 951 (10,1 %) | 204 (7,3 %) | 1130 (8,5 %) | 7,9 |
| C constantes (cargas escalares) | 98 (4,6 %) | 89 (3,8 %) | 32 (2,6 %) | 57 (0,6 %) | 92 (3,3 %) | 250 (1,9 %) | 2,8 |
| D memoria vectorial/LDS/export | 19 (0,9 %) | 30 (1,3 %) | 23 (1,9 %) | 997 (10,6 %) | 17 (0,6 %) | 206 (1,6 %) | 2,8 |
| E direcciones propias | 129 (6,1 %) | 149 (6,3 %) | 42 (3,5 %) | 602 (6,4 %) | 18 (0,6 %) | 585 (4,4 %) | 4,6 |
| F valor | 481 (22,7 %) | 753 (32,1 %) | 139 (11,4 %) | 2837 (30,2 %) | 954 (34,2 %) | 3421 (25,8 %) | 26,1 |
| G control | 62 (2,9 %) | 58 (2,5 %) | 121 (9,9 %) | 472 (5,0 %) | 65 (2,3 %) | 647 (4,9 %) | 4,6 |
| H copias | 131 (6,2 %) | 159 (6,8 %) | 91 (7,5 %) | 227 (2,4 %) | 172 (6,2 %) | 921 (6,9 %) | 6,0 |
| I derrames SGPR | 0 | 0 | 0 | 0 | 0 | 591 (4,5 %) | 0,7 |
| J `s_delay_alu` | 294 (13,9 %) | 315 (13,4 %) | 182 (15,0 %) | 1005 (10,7 %) | 368 (13,2 %) | 1978 (14,9 %) | 13,5 |
| K esperas | 123 (5,8 %) | 127 (5,4 %) | 58 (4,8 %) | 1006 (10,7 %) | 140 (5,0 %) | 614 (4,6 %) | 6,1 |
| **total** | 2115 | 2347 | 1217 | 9380 | 2792 | 13263 | |

### Consola → final, por grupo equivalente [medido]

| grupo (consola → final) | 68104244 | 172b4113 | 9b71eab7 | a1d865bd | 8f127118 | 071749f3 |
|---|---|---|---|---|---|---|
| `s_load`+`s_buffer_load` → A+B+C | 31 → 876 (+40 % del final) | 32 → 756 (+31 %) | 19 → 561 (+45 %) | 35 → 2234 (+23 %) | 63 → 1058 (+36 %) | 295 → 4300 (+30 %) |
| memoria vectorial → D | 19 → 19 | 33 → 30 | 20 → 23 | 321 → 997 (+7 %) | 33 → 17 | 153 → 206 |
| VALU+SALU → F+E | 411 → 610 (+9 %) | 470 → 902 (+18 %) | 293 → 181 (−9 %)¹ | 3415 → 3439 (0 %) | 601 → 972 (+13 %) | 2862 → 4006 (+9 %) |
| saltos+EXEC → G | 44 → 62 | 44 → 58 | 50 → 121 (+6 %) | 282 → 472 (+2 %) | 38 → 65 | 262 → 647 (+3 %) |
| → H copias | 0 → 131 (+6 %) | 0 → 159 (+7 %) | 0 → 91 (+7 %) | 0 → 227 (+2 %) | 0 → 172 (+6 %) | 0 → 921 (+7 %) |
| → I derrames | 0 | 0 | 0 | 0 | 0 | 0 → 591 (+4 %) |
| → J `s_delay_alu` | 0 → 294 (+14 %) | 0 → 315 (+13 %) | 0 → 182 (+15 %) | 0 → 1005 (+11 %) | 0 → 368 (+13 %) | 0 → 1978 (+15 %) |
| esperas → K | 29 → 123 (+4 %) | 32 → 127 (+4 %) | 40 → 58 | 279 → 1006 (+8 %) | 54 → 140 (+3 %) | 466 → 614 |

¹ El shader de sombras arma en la consola sus propios índices de descriptor con SALU; en el final esa
aritmética cae en A (alimenta descriptores), por eso F+E queda por debajo.

### Los 72 objetivos medibles [medido, `data/all.tsv`]

| grupo | shaders | final | A | B | C | D | E | F | G | H | I | J | K |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| mesh | 24 | 75.755 | 21,2 | 9,4 | 3,6 | 1,3 | 4,2 | 23,8 | 5,0 | 8,6 | 3,9 | 13,2 | 5,6 |
| vertex | 10 | 6.661 | 31,3 | 9,9 | 4,1 | 2,0 | 3,2 | 14,7 | 8,3 | 7,8 | 0,0 | 13,4 | 5,4 |
| compute sin rt | 24 | 139.477 | 10,1 | 6,7 | 1,3 | 4,5 | 4,6 | 31,9 | 12,5 | 5,0 | 4,3 | 12,3 | 7,0 |
| rt_vbuffer | 14 | 903.857 | 6,8 | 7,1 | 2,1 | 1,4 | 4,5 | 32,8 | 6,7 | 5,7 | 15,1 | 13,6 | 4,3 |
| **todos** | 72 | 1.125.750 | 8,3 | 7,2 | 2,1 | 1,8 | 4,5 | 31,9 | 7,3 | 5,8 | 12,9 | 13,4 | 4,7 |

Por unidad (72 objetivos) [medido, `scripts/units.py`]:

- **SALU 355.920** (consola 66.943): A 72.975, B 55.186, F 85.893, G 57.960, H 56.692, E 27.214.
  La maquinaria de vistas (A+B) es el 44 % del aumento de SALU; las copias el 20 %.
- **VALU 497.266** (consola 258.887): F 273.603 (×1,06 la consola), **derrames 145.408**, B 26.147,
  E 23.201, A 10.687, G 9.682, H 8.538.
- SMEM 34.118: C 23.841 (constantes), A 10.277 (registros, tabla, heap).

## 4. Atribución a código del traductor

### A — búsqueda de la vista (modo `records`) [leído + medido]

Ejemplo, primera vista de `9b71eab7` (bloque BB0, `shaders/9b71eab7691c71b8.txt`): la consola hace
`s_load_dwordx4 s[24:27], s[12:13], 0x40` y listo. El final:

```
s_mov_b32 0x1fff7d ; s_min_u32 …, s16 ; s_lshl 5 ; s_load_dwordx4 heap,0x50  ← vista de registros  (records_handle, lower.rs:11902-11913; el s_min contra s16 lo pone vkd3d-proton [inferido])
s_min_u32 0x1ffffd … ; s_lshl 5 ; s_load_dwordx4                            ← vista de la tabla   (records_table_handle, 11947-11963)
s_add_u32 ud,64 ; s_bfe_u32 0x1b0005 ; s_lshl 5                             ← localizador (base+off) & !31 (fixed_locator, 11853-11883)
s_buffer_load_dwordx4 registros[loc]                                         ← record_load (11936-11945)
s_lshr 30 ; s_cmp_eq ×3 ; s_bfe 0x160008 ; s_add ; s_min ; s_cselect ×2 ; s_lshl 4
s_buffer_load_dwordx4 tabla[fila]                                            ← record_range (11965-12023)
s_cselect ; s_bfe 0x80000 ; s_and ; s_mul por SCC ; s_add ×3 (acarreo) ; s_cmp ; s_cselect ; RECORD_TAG …
s_sub/s_cmp (RECORDS_SPACE) ; s_lshl 1 ; s_lshr 31 ; s_or ; s_min 63 ; s_add ; s_min ; s_lshl 5
s_load_dwordx4 heap[bloque]                                                  ← address_view (12126-12158) + heap_handle_at (shader.rs:553)
```

~45 instrucciones más ~10 `s_delay_alu` y ~5 copias de SCC por vista distinta. Las texturas y vistas
tipadas usan `record_slot` (12043-12093): un hash de 6 multiplicaciones y dos lecturas de la tabla de
lugares antes del `s_load_dwordx8` [leído; 197 multiplicaciones del hash en `071749f3`, medido].

- Las vistas de lugar fijo se calculan **en el bloque de entrada** (`handle`, `lower.rs:11724-11731`:
  `self.cur = entry`): 78 % de A está en BB0 en `68104244` [medido]. Eso alarga la vida de 4–8 SGPR
  de descriptor más base y longitud por vista durante todo el programa (ver I).
- Las vistas de índice dinámico se rehacen por bloque (cachés `handles`, `record_ranges` con clave
  `(self.cur, …)`). En el final, NIR/ACO ya fusionaron las repetidas en bloques dominados: quedan 66
  cargas de registro repetidas de 3.588 en los 72 objetivos, todas en bloques hermanos [medido].
- El descriptor del bloque de 2 GiB se recarga del heap en cada bloque que lo usa (en `a1d865bd`, 82
  `s_load_dwordx4` para 15 índices distintos, uno de ellos 30 veces) [medido]; eso lo hace el
  camino vkd3d-proton/NIR (carga de descriptor junto al uso), no el traductor [inferido].

### B — límites por acceso [leído + medido]

`at()` (`lower.rs:12173-12187`): por cada acceso, `base+off`, `off+alcance-1 < len`, `select(…, -16)`.
En las cargas escalares de un SRV (`smem`, `lower.rs:10007-10054`) el bucle `for k in 0..count`
hace **una carga y un `at()` por dword** salvo con `WIDE` (bit 64, `10024`): un
`s_buffer_load_dwordx16` de la consola sale como 16 × (`s_add_u32 x,4k` + `s_cmp_lt_u32 4k+3,len` +
`s_cselect -16` + `s_buffer_load_dword`) + `s_delay_alu` [medido en `68104244`]. En
`raw_dwords` (`9827-9865`, constantes por tabla y `WIDE`) hay un `at()` por grupo de 4 y un
`select` a 0 por cada dword siguiente.

### C — constantes [medido]

`68104244`: la consola lee 100 dwords con 19 `s_buffer_load*`; el final 92 `s_buffer_load_dword`
sueltos + 4 `x4` de datos. Origen: el mismo bucle por dword de `smem` (arriba).

### D — accesos vectoriales partidos en dwords [medido + inferido]

`a1d865bd`: 213 `buffer_load_dwordx4` y 10 `x2` de consola → 837 `buffer_load_dword` (mismo vaddr,
`offset:4/8/12`). En los 72 objetivos hay 21.458 `buffer_load_dword`, 3.046 `x3` y 14 `x4` [medido].
El traductor emite **una** `rawBufferLoad` de 4 componentes (`buffer`, `lower.rs:17645-17656`)
[leído]: el corte ocurre después. En los ejemplos mirados (`071749f3`), los `x3` que sí se juntan son lecturas propias del
traductor con offset `x<<5`/`x<<4` (sin `select`); las de datos del título tienen offset
`select(dentro, base+off, -16)` [medido]. Hipótesis [inferido]: el vectorizador de NIR, con
robustez de buffers, no puede probar que `offset+12` no da la vuelta y no las une. Arrastra además
~700 esperas `s_waitcnt` de más en `a1d865bd` (K 279 → 1006).

### E/F — valor y direcciones propias [medido]

En total F ≈ 1,06 × VALU de consola. Lo que agrega el traductor ahí: multiplicaciones legacy que
quedaron como `v_mul_f32`+`v_cmp`+`v_cndmask` (`legacy_mul`, `lower.rs:6019-6060`, ver PR 257),
decodificación por software de formatos (`format_load`, `lower.rs:11291`: un
`tbuffer_load_format_xy` son ~62 instrucciones de IR, `runs/alu-data/by-mnemonic.tsv`), y en pixel
shaders las lecturas de quad. Las dimensiones de texturas (`resinfo`) salen de bits del descriptor
que RADV decodifica (`s_load_dwordx8` → `s_bfe`), no del traductor.

### G/H/J/K

- G: el flujo estructurado no es el problema en estos shaders: +1–6 % [medido].
- H: 10.673 copias de SCC a SGPR en los 72 [medido], más los `s_cmp_lg x,0` que rehacen SCC desde ellas: vienen
  de los `select` sobre booleanos escalares, sobre todo de A/B (`record_range`:
  `select(valid, len, 0)` → `s_mul_i32 x, scc`, `lower.rs:12017-12019`). El resto son copias del RA.
- J: `s_delay_alu` es ~13–15 % de todo lo demás en cada categoría; no es atribuible por separado.
- K: crece donde se parten cargas (D) y por las cargas escalares por dword.

## 5. `v_readlane`/`v_writelane`: derrames de SGPR [medido]

- `v_writelane` = "Spilled SGPRs" de RADV en **193 de 193** shaders medibles (68.665 = 68.665 en los
  objetivos); `v_readlane` 76.743 son las recargas (más unas pocas operaciones de carril reales, p. ej.
  16 en `CS_Texture2DMipmap4_RGBA` con 0 derrames). Los shaders con derrames tienen "Pre-Sched SGPRs"
  de 150–330 contra ~106 disponibles.
- No vienen de wave32/wave64 ni de operaciones de carril emuladas.
- Qué se derrama (productor del SGPR de cada `v_writelane`, los 22 objetivos con derrames):
  valores del shader 34,8 %, cargas de constantes 20,9 %, **cargas de la maquinaria de vistas 18,3 %**,
  **cálculo de la maquinaria (base, longitud) 9,5 %**, control 7,0 %, direcciones 5,1 %,
  límites 3,4 %. O sea ~31 % por A+B.
- Causas del lado del traductor: las vistas fijas calculadas en el bloque de entrada
  (`lower.rs:11724-11731`), y por vista base+longitud además del descriptor; las constantes partidas en
  dwords no cambian el número de SGPR pero sí impiden cargas anchas [inferido].

## 6. Tamaño de onda [medido + leído]

`data/wave.tsv`: tamaño final deducido del ancho de EXEC/VCC en el listado, contra `console_wave64`.

| | shaders | consola | host |
|---|---:|---|---|
| mesh | 24 | wave64 | wave64 |
| vertex | 10 | wave64 | wave64 |
| pixel | 121 | 63 wave32 + 58 wave64 | wave64 todos |
| compute | 24 | wave32 | wave32 |
| compute | 14 | wave64 | wave64 |

En compute, el host corre siempre con el ancho de la consola; en gráficos RADV corre wave64 (el pixel
wave32 de consola corre wave64 en el host: le sobran lanes, no instrucciones). El camino que parte una
onda de 64 en dos de 32 (`halves`/`exchange`, `lower.rs:2419-2529`) solo se activa con
`host_max_wave() == 32`; en esta máquina el host declara 32..64 (`runs/alu-data/REPORT.md`) y no se usa.
**Nada del ×5,3 SALU ni de las lanes viene del tamaño de onda.** En wave64 las máscaras son `_b64`
pero son las mismas instrucciones.

## 7. `s_delay_alu`

`s_delay_alu` lo inserta ACO para RDNA3 entre instrucciones dependientes cercanas; las cadenas SALU de
la maquinaria (cada paso depende del anterior) generan sobre todo `salu_cycle_1` [medido en los
listados]. Baja con A+B.

## 8. El shader anómalo `b538852f58c99307` (`CS_ScreenProbes_ActivateProbes_9083c094`)

- **El contenedor tiene un solo programa** (`containers found 1`, `decoded programs 1`, Cs de
  488.960 bytes): **88.862 instrucciones decodificadas** [medido]. El censo
  (`apps/victory/src/translate.rs:733-777`, `census_line`) cuenta las instrucciones de los bloques del
  programa IR (lo alcanzable): 85.481. No hay error de conteo.
- **Es código real: una búsqueda de vecinos desenrollada** por el compilador de la consola en 3.281
  hojas: cada una calcula una dirección (6 `v_mul_lo_u32` + `v_add3_u32`), lee un texel
  (`buffer_load_format_x … idxen`), prueba el bit 29 (`v_and 0x20000000`, `v_cmpx_eq 0`), marca
  (`v_or_b32 v17, 8, v9`) y sale con `s_cbranch_execz`. Mnemónicos: 19.707 `v_mul_lo_u32`, 9.902
  `s_cbranch_execz`, 3.300 `v_cmpx_eq_u32`, 3.292 `s_and_saveexec_b64`, 3.281 `buffer_load_format_x`
  [medido, `data/b538852f58c99307-consola-extracto.txt`]. El resultado (`v9`) se usa: se desplaza
  26 bits y se guarda con `buffer_store_dwordx3` al final.
- **El traductor lo emite casi entero y su limpieza lo reduce** [medido en `runs/alu-data`]:
  `OPT=0` 88.713 instrucciones IR (3.337 cargas, 24.291 bloques); `OPT=1` (solo `DEAD`) 26.710
  (490 cargas); `OPT=3` 15.406 (392 cargas, 3.600 bloques); `OPT=63` 10.929. El final tiene 17.684
  instrucciones y 345 `buffer_load_format_x` [medido].
- O sea: la pasada exacta de código muerto (`bitcode/opt.rs`, `DEAD`) encuentra que el resultado de
  ~88 % de las cargas no llega a ningún efecto en el programa traducido. El compilador de la consola
  hace su propia eliminación de código muerto antes de asignar registros, así que en la consola cada
  carga llega a algún resultado en algún carril. **Una de dos** [inferido, no determinado]: el
  traductor sabe algo que el compilador de la consola no (improbable con `DEAD` solo, que es
  sintáctico), o la traducción pierde una dependencia — por ejemplo, una escritura de `v17` bajo
  máscara (`v_mov_b32 v17, v9` al empezar la hoja siguiente) tratada como si cubriera todos los
  carriles, lo que vuelve muerto el `v17` anterior. Vale la pena verificarlo (salida de este
  dispatch con `VICTORY_SHADER_OPT=0` contra 63, o contra la consola): si es lo segundo, es un error
  de corrección (sondas mal activadas), no un problema de rendimiento.

## 9. Cambios propuestos, por impacto estimado

Estimaciones sobre los listados medidos, en instrucciones finales. "J proporcional" = se suma
~15 % por los `s_delay_alu` que acompañan a lo que se quita.

| # | cambio | ¿existe? | ahorro en los 6 elegidos | ahorro en los 72 | dificultad | riesgo |
|---|---|---|---|---|---|---|
| 1 | **Vistas crudas sin decodificar en la GPU**: que el host escriba en el registro de cada vista lo que hoy calcula `record_range`+`address_view` (slot del heap de una vista con el rango exacto de la del título, o slot de bloque + base + longitud ya resueltos), y que el traductor haga `record_load` → `s_load_dwordx4`. Con una vista de rango exacto el hardware hace el chequeo de límites por dword (como la consola) y `at()` desaparece | nuevo (traductor + host, `RECORDS_REVISION`) | A×0,9 + B + J prop. (+31 % de I en rt): 68104244 −39 %, 172b4113 −30 %, 9b71eab7 −46 %, a1d865bd −25 %, 8f127118 −37 %, 071749f3 −34 % [inferido] | ~21 % (≈236 k) [inferido] | alta: el host tiene que reescribir registros cuando cambian las entradas de la tabla a las que apuntan; heap de vistas por rango | medio: coherencia registro↔tabla; la semántica fuera de rango por dword mejora (es la del hardware) |
| 2 | **Una sola comprobación por instrucción de consola en cargas escalares** (`smem` SRV, `lower.rs:10030-10053`): si `off+4n-1 < len` (uniforme, un salto escalar barato) cargar `x4/x8/x16` de una; si no, el camino por dword actual | nuevo; `WIDE` (bit 64) es una parte | 68104244 ≈ −8–12 %, 172b4113 ≈ −7 %, pixel ≈ −8 %, ped ≈ −1 % [inferido] | ≈ −5 % [inferido] | baja-media | bajo (mismo resultado; conserva lobomfz/VIctory-xmem#18) |
| 3 | **No calcular las vistas fijas en el bloque de entrada** (`lower.rs:11724-11731`): calcularlas en el primer bloque que domina sus usos, o rehacerlas cerca del uso, para bajar la presión de SGPR | nuevo | 0 en los mesh/pixel/ped (no derraman); en rt hasta −31 % de I ≈ −1,4 % de `071749f3` | hasta ≈ −4 % (I×0,31) [inferido] | media | bajo en corrección; puede subir A si se repite en bloques hermanos |
| 4 | **Que las cargas vectoriales de datos vuelvan a ser `x2/x4`**: dar al offset de `at()` una forma que el vectorizador acepte (offset con cota conocida que no dé la vuelta; p. ej. bloques de 2 GiB − margen y el marcador fuera de rango dentro del margen) | nuevo; requiere experimento | `a1d865bd` ≈ −13 % (−600 VMEM, −600 esperas) [inferido] | ≈ −2 % | media (experimento con un shader primero) | medio: el marcador fuera de rango debe seguir leyendo 0 |
| 5 | **PR 257** (`47f5223`, legacy multiply en la forma `min(|a|,|b|)==0`) | upstream | 68104244 −1,2 %, 172b4113 −1,4 %, 9b71eab7 0, a1d865bd −1,7 %, 8f127118 −0,4 %, 071749f3 −0,9 % [medido el patrón `v_mul_f32`+`v_cmp_*_f32 0`+`v_cndmask 0`] | −0,49 % (5.524) | trivial (está hecho) | bajo: el cero pasa a ser +0 como en la consola |
| 6 | `WIDE` (bit 64, `VICTORY_SHADER_OPT=127`/`255`) | existe | 68104244 ≈ −3 %, otros mesh/pixel −2–3 %, ped ~0 [inferido: ¾ de las `s_buffer_load_dword` de SRV] | ≈ −1,5 % | nula | bajo |
| 7 | **PR 166** (`36df108`, directorio y registros puros para CSE) | upstream | 0 en los seis [medido: 0 cargas de registro repetidas en bloques dominados; el directorio de páginas no aparece] | ≈ 0 (66 repetidas, todas en bloques hermanos; el directorio solo en 3 objetivos, 1–3 veces) | trivial | bajo |
| 8 | `DOM_LOADS` (bit 128, `VICTORY_SHADER_OPT=191`) | existe | ≈ 0 [inferido: NIR ya fusiona cargas reordenables en bloques dominados; no quedan repetidas] | ≈ 0 | nula | bajo |
| 9 | Formatos por hardware: `tbuffer_load_format_*` por una vista tipada (gemela) en lugar de `format_load` por software | nuevo | pequeño en estos (2 cargas con formato por mesh) | no medido en el final; en IR ~62 instrucciones por `tbuffer_load_format_xy` | media | medio |

Con 1+2+3 juntos lo que queda de A+B+C se acerca a los `s_load`/`s_buffer_load` de la consola, y por
proporcionalidad J y H bajan con ellos: es el único cambio que mueve el ×3,8 de forma visible
(a ~2,3–2,6 en mesh/pixel, estimado [inferido]). PR 257 y `WIDE` son baratos y suman 1–4 %.
PR 166 y `DOM_LOADS` no aportan en estos shaders (sí en el constructor de BVH/trazado con `memory()`).

## 10. Lo que no se pudo determinar

- El DXIL no se pudo desensamblar (sin `dxc.exe`/`dxil-dis`; el `llvm-dis` del sistema no lee la
  bitcode de DXIL). Se usó el censo por categoría.
- Por qué exactamente las `rawBufferLoad` de 4 dwords salen como 4 `buffer_load_dword` (paso dxil-spirv
  o vectorizador de NIR): solo la correlación con el `select` del offset.
- Si la eliminación del 88 % de las cargas de `b538852f58c99307` es correcta.
- El ahorro real de las propuestas 1–4: son estimaciones sobre los listados actuales; ACO puede
  reasignar registros y cambiar J/H de otra forma.
- El origen del `s_bitset0_b32 14` sobre cada descriptor del heap y del `s_min_u32` contra `s16` antes
  de cada `s_load` del heap: no están en el DXIL del traductor (se atribuyen a vkd3d-proton/RADV
  [inferido]); son ~2 instrucciones por descriptor.
- La clasificación A/E y B/F es heurística (§1); las cifras por categoría tienen un margen de unos
  pocos puntos.

## Archivos

- `shaders/<hash>.txt`: los seis shaders, consola y final anotados, con la estructura del DXIL (censo).
- `data/summary.tsv`: la tabla por shader; `data/all.tsv`: las categorías de los 72 objetivos;
  `data/wave.tsv`: tamaño de onda y derrames de 193 shaders;
  `data/b538852f58c99307-consola-extracto.txt`: el anómalo.
- `scripts/`: `disasm.sh` (wine, desensamblado de consola), `aco.py` (parser y flujo de datos),
  `classify2.py` (categorías), `report.py` (archivos por shader), `all.py`, `units.py`, `wave.py`,
  `pr257.py`. Usan rutas fijas a `/tmp/opencode/isa-why` (donde están las copias de los contenedores
  y los desensamblados de consola).
