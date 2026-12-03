# Código final de RADV contra el código de consola, shader por shader

Medición del 2026-12-03 sobre la RX 7700 XT (RADV NAVI32, Mesa 26.3.1 parcheado de `deps/mesa-inst`, commit base `fec8830`), con `victory.exe` de `port-razda` (`2ab6005`, binario del 2026-12-02 23:40) y el vkd3d-proton del prefix. No se compiló ni se modificó nada del repositorio.

## Resultado en una línea

Se midieron **los 73 shaders objetivo** y **121 pixel shaders** que los acompañan. El código que corre en la placa tiene, shader por shader, **una mediana de 3,84 veces las instrucciones del original de consola** (cuartiles 3,22 y 4,17; media geométrica 3,57). Sumando instrucciones: 1.125.800 contra 378.569, **2,97×** (3,78× si se saca un shader cuyo `console_instr` es anómalo, ver salvedades); ponderado por `events_in_frame`, **3,66×**. De las instrucciones finales, el 13,4 % son `s_delay_alu` (relleno de espera propio de RDNA3, que la consola no tiene): sin ellas la suma da 2,57× y la ponderada 3,17×. Los pixel shaders dan 2,85× sumados (mediana por shader 2,89).

## Archivos

| archivo | contenido |
|---|---|
| `results.tsv` | una fila por shader medido (73 `target` + 121 `pixel_partner`), con el pipeline que lo representa |
| `variants.tsv` | las 370 mediciones: cada shader en cada pipeline en que se lo compiló |
| `blocks.tsv` | lo mismo tal como sale del parseo del primer pase, con las verificaciones |
| `asm.tsv` | segundo pase: cuántas veces aparece cada instrucción en el listado final de ACO, por shader y pipeline |
| `selected.tsv` | los 217 pipelines hechos y a qué objetivos sirven |
| `raw/` | 217 logs crudos del primer pase (`RADV_DEBUG=shaderstats`), `<índice>_<clave>.log` |
| `raw-asm/` | 217 logs crudos del segundo pase (con el listado de instrucciones; 225 MB) |
| `scripts/` | lo que se corrió (tienen rutas fijas a `/tmp/opencode/isa`, donde se trabajó) |
| `cache-guard.txt` | huella de las cachés reales antes y después |

Columnas de `results.tsv`: `console_instr` e `ir_total` son los de `targets.tsv` (para los pixel shaders, `c_total` y `total` del censo `opt63_after_origin.tsv`); `final_instr` es "Instructions" de RADV y `final_code_size` es "Code size" (bytes); `final_*` son las demás estadísticas de RADV tal cual; `final_s_delay_alu`, `final_s_waitcnt*`, `final_s_clause`, `final_s_nop`, `final_s_setprio` salen del listado del segundo pase; `final_instr_wo_delay_alu` = `final_instr` − `final_s_delay_alu` (única resta hecha, en columna aparte) y `ratio_wo_delay_alu_console` su razón; `final_valu_ops` = VALU + VOPD (una VOPD son dos operaciones vectoriales en una instrucción y RADV la cuenta una vez en "VALU"); `console_*` es el desglose del censo; `pipelines_measured` y `final_instr_min/median/max` dicen en cuántos pipelines se midió el shader y cuánto cambió.

## Método

### Qué hace `warm --these` y qué lee y escribe (leído en el código antes de correr)

- `apps/victory/src/warm.rs`, `make()`: para cada índice de la lista toma su entrada en `known-pipelines.bin` (clave de 16 bytes, y por shader: etapa y BLAKE3 del contenedor de consola, más el estado gráfico), lee los contenedores de `known-shaders.bin` y llama a `HostPipeline::new`. Imprime `at N` antes y `made N <ms> <1|0>` después.
- El `dxil_hash` de `targets.tsv` son los primeros 16 dígitos hexadecimales de ese BLAKE3 (`pipeline.rs`, `shader()`), así que la entrada del catálogo dice directamente qué shaders componen cada pipeline (`scripts/index.py`, sin tocar nada).
- Lecturas y escrituras, todas bajo `VICTORY_CACHE_DIR`: lee `pipelines/known-*.bin`; traduce cada shader por `shaders/` (lo lee, y **escribe y hasta borra entradas** si falta o es de otro traductor: `shader_cache.rs`, `cached_by`); crea el pipeline por `prepared::pipeline`, que **si existe `pipelines/native-…/<clave>.pso` lo carga** (y entonces RADV no compila) y si no lo crea y **escribe el `.pso`**; puede escribir `pipelines/rectangle-stages/` y `pipelines/warm-crashes.log`.
- `main()` pone `VKD3D_SHADER_CACHE_PATH=0` en el proceso: la caché en disco de vkd3d-proton no interviene.

Como en la caché real escribe y puede borrar, **no se usó la caché real para nada**: `VICTORY_CACHE_DIR` fue una carpeta descartable (`/tmp/opencode/isa/work/cache`) con `shaders/` vacía (cada shader se tradujo de nuevo con el mismo binario) y en `pipelines/` solo una copia de `known-shaders.bin` y `known-pipelines.bin`.

### Entorno (`scripts/one.sh`)

Las mismas variables que arma `run.sh` para `warm` (copiadas de `run.sh` y `env.sh`, incluido `run.conf` y la baja de `VICTORY_FFX_SCALE` del perfil Series S), mismo `VK_DRIVER_FILES` (Mesa parcheado), mismo prefix (Proton `cachyos-11.0-20261015-slr`, vkd3d-proton del prefix), mismo `RADV_PERFTEST=nosam`, directorio de trabajo en la raíz del repositorio. Diferencias, todas ajenas a la compilación:

```
VICTORY_CACHE_DIR=Z:\tmp\opencode\isa\work\cache   VICTORY_DATA_DIR=Z:\tmp\opencode\isa\work\data
MESA_SHADER_CACHE_DISABLE=true   MESA_SHADER_CACHE_DIR=/tmp/opencode/isa/work/mesa-cache
VKD3D_SHADER_CACHE_PATH=/tmp/opencode/isa/work/vkd3d-cache
RADV_DEBUG=shaderstats                      # segundo pase: shaderstats,asm,vs,gs,ps,mesh,cs
```

y el proceso corre dentro de `unshare -rnm` (como `run.sh`, sin el `systemd-run` del tope de memoria) con **todo el repositorio montado de solo lectura salvo el prefix**:

```
mount --bind $X/local/prefix $W/prefix-hold;  mount --bind $X $X;  mount -o remount,bind,ro $X
mount --bind $W/prefix-hold $X/local/prefix
tools/play-wine.sh victory.exe warm --these 0,<índice>
```

(el script se niega a seguir si `local/cache`, `local/mesa-cache`, `local/vkd3d-cache`, `local/data`, `crates` o `apps` resultan escribibles, y si hay un `victory.exe` corriendo).

### Un proceso por pipeline, sin paralelismo (`scripts/campaign.sh`)

`victory.exe warm --these 0,<índice>`: el pipeline 0 del catálogo (un compute que no es objetivo) va primero como **cebador**: al abrir el dispositivo, Victory y vkd3d-proton compilan unos 60 shaders propios, y todos caen en la ventana del cebador (entre `at 0` y `made 0`). Lo que RADV imprime entre `at <índice>` y `made <índice>` es solo del pipeline medido. Antes de cada proceso se borran de la carpeta descartable todos los `.pso` menos el del cebador, para que nada se cargue hecho. Los 217 pipelines del primer pase suman 48 s entre `at` y `made` (el más lento, 2,2 s).

### Qué pipeline por shader (`scripts/select.py`, `scripts/build.py`)

Por cada objetivo se hicieron **todos** los pipelines del catálogo que lo contienen y que alguna corrida dibujó (`early-pipelines.txt`); para los dos objetivos que no tienen ninguno ahí (`071749f385c35640`, `b208a056b297b48d`, compute de un solo pipeline) se hizo el único que hay. Son 217 pipelines (64 de una etapa, 153 de dos); 215 están en `early-pipelines.txt` y 187 en `first-use-s.txt`.

En `results.tsv` cada shader lleva **un** pipeline, elegido sin mirar el resultado: el que esté en `first-use-s.txt` (dibujado en la última corrida con perfil Series S), si no el de `first-use-x.txt`, si no el de menor índice en el catálogo; a igualdad, el de menor índice. Para un pixel shader se prefiere el pipeline representativo de su objetivo. `variants.tsv` tiene todos, y la tabla "medidos en más de un pipeline" dice cuánto cambia.

### Atribución

RADV imprime un bloque por etapa con nombre ("Compute Shader", "Mesh Shader as NGG", "Vertex Shader as ESGS", "Pixel Shader", "Geometry Shader"). En los 217 pipelines hubo **exactamente un bloque por etapa y ninguna variante**: 370 bloques, 0 sin atribuir. Único caso que no es uno a uno:

- **Los 60 pipelines de `VS_TiledLighting` (`1d7b30217b395cd8`) son de listas de rectángulos.** Victory les agrega una etapa de geometría generada por el traductor (`rect_list_gs`) y RADV funde el vertex shader dentro de ella: sale un solo programa, "Geometry Shader" (675 instrucciones), y ningún bloque de vértices. Se lo asigna al vertex shader con la nota `merged VS+GS`. Es código que corre de verdad en la placa por ese shader, pero incluye la etapa agregada.

### Verificaciones

1. **Compilación real y no acierto de caché.** Con el `.pso` presente en la carpeta de trabajo RADV no imprime nada para ese pipeline (visto con el cebador: imprime la primera vez, nunca más; la caché de Mesa en disco no hace falta para eso, porque el `.pso` de vkd3d-proton lleva adentro el binario del driver). En las 217 mediciones el `.pso` no existía, RADV imprimió y `made` terminó en `1`.
2. **Mismo DXIL, firma raíz y estado que en la caché del juego.** La carpeta que el proceso creó se llama `native-shadow-bounds-1+cull-write-pages-1-9e591e60a7fc6592`: la misma huella (traductor + opciones + driver + adaptador) que la carpeta más reciente de la caché real (archivos hasta el 2026-12-02 23:21). Y los primeros 32 bytes de cada `.pso` (hash del DXIL traducido, la firma raíz y el estado) son iguales a los del `.pso` real de la misma clave: **217 de 217**.
3. **Mismo código máquina que en la caché del juego.** De cada `.pso` hecho acá se extrajo el código máquina de cada shader (formato de `radv_shader_serialize`, ubicado por tamaño y por el "Hash" de las estadísticas) y se buscó byte a byte dentro del `.pso` real: **está en 370 de 370**. Es decir, lo medido es literalmente el código que el juego carga de su caché; `RADV_DEBUG=shaderstats` solo agrega 112 bytes de estadísticas por shader al archivo. (Además, sin `shaderstats`, de dos pipelines de prueba uno salió idéntico byte a byte al `.pso` real; el otro, cuyo archivo real es anterior a la biblioteca de Mesa instalada hoy, tiene el mismo tamaño y difiere en 6 bytes fuera del hash.)
4. **Segundo pase coherente con el primero.** Con `RADV_DEBUG=shaderstats,asm,vs,gs,ps,mesh,cs` los 370 bloques dan el mismo "Hash" e "Instructions" que en el primer pase. El listado ("After lowering to hw instructions", el programa final de ACO; no hay desensamblador de LLVM en este Mesa) tiene entre 0 y 55 instrucciones más que "Instructions" (≤ 0,08 %): son `s_inst_prefetch`, `s_nop` de alineación de bucles y saltos largos que el ensamblador agrega después de tomar la estadística.
5. **Datos de entrada.** `console_instr` e `ir_total` de `targets.tsv` coinciden con `c_total` y `total` del censo en los 73.

## Salvedades

- **Son cuentas estáticas** (instrucciones en el programa), no instrucciones ejecutadas: bucles y ramas no pesan. `events_in_frame` pondera por usos, no por invocaciones ni por hilos.
- **"Instructions" de RADV incluye todo** lo que ACO emite: `s_delay_alu` (13,4 % en los objetivos), `s_waitcnt*` (3,9 %), `s_clause`, ramas y copias de registros ("Copies", 10,3 %, ya contadas dentro). La consola (RDNA2) no tiene `s_delay_alu`; sí tiene esperas y cláusulas, que `console_instr` cuenta. Por eso la única resta que se ofrece es la de `s_delay_alu`. Una VOPD (dos operaciones vectoriales en una palabra) cuenta como una instrucción: hay 30.984 en los objetivos, casi todas en `rt_vbuffer`.
- **El aumento es sobre todo escalar**: en los objetivos la consola tiene 258.887 VALU y 66.943 escalares (`c_sop`); el código final tiene 498.226 VALU (30.984 de ellas son VOPD, que hacen dos operaciones) y 356.134 SALU: ×1,9 en instrucciones vectoriales (×2,0 en operaciones) y ×5,3 en escalares. Las instrucciones `v_readlane`/`v_writelane` suman 12,9 % del código final.
- **`b538852f58c99307` (`CS_ScreenProbes_ActivateProbes`) tiene `console_instr` = 85.481 con `ir_total` = 10.929**: es el único cuyo original es mucho mayor que su traducción, y su razón (0,21) arrastra la familia `indirect_light` a 0,73. No se investigó por qué (no es parte de esta medición); las tablas dan la familia y el total con y sin él.
- **La suma simple la domina `rt_vbuffer`** (14 shaders, 59 % de las instrucciones de consola y 80 % de las finales). Para "cuánto más grande es un shader típico" sirve la mediana por shader (3,84); para "cuánto código más hay en el cuadro", la ponderada.
- **El pipeline elegido cambia poco el número del objetivo**: de los 25 objetivos medidos en más de un pipeline, 19 dan exactamente lo mismo en todos; los otros 6 varían entre 1,6 % y 25 % (RADV enlaza las etapas y quita del mesh/vertex shader las salidas que el pixel shader de turno no lee).
- **Sombras sin pixel shader**: 7 de los 9 objetivos de `shadows` se dibujan en pipelines de una sola etapa; solo 2 pixel shaders acompañan a esa familia.
- **Pixel shaders sin `events_in_frame`**: `targets.tsv` no trae sus usos, así que su tabla no está ponderada. Los 121 son todos los que aparecen junto a un objetivo en algún pipeline dibujado (60 son los de `VS_TiledLighting`, 31 los de `ptfx_VS`); se da aparte la tabla de los 26 que están en el pipeline representativo de cada objetivo. Ninguno quedó reducido a `s_endpgm` (pasa cuando el estado del pipeline no escribe nada: se vio en un pipeline de prueba ajeno a los objetivos).
- **Programas de geometría como NGG**: los vertex shaders salen como "Vertex Shader as ESGS" y los mesh shaders como "Mesh Shader as NGG"; la cuenta incluye lo que RADV agrega para emitir primitivas.
- **Tamaño de onda y registros** no se compararon; `console_wave64` y "Subgroups per SIMD" están en `results.tsv` tal cual.
- **Familias**: `targets.tsv` no tiene objetivos de vértices en `shadows` ni pixel shaders propios; la familia de un pixel shader es la del objetivo que acompaña (si acompaña a varios, la del de más eventos).

## Cachés reales: no se tocaron

- Nunca se pasaron al proceso (`VICTORY_CACHE_DIR`, `VICTORY_DATA_DIR`, `MESA_SHADER_CACHE_DIR`, `VKD3D_SHADER_CACHE_PATH` apuntaron a `/tmp/opencode/isa/work`), y además estaban montadas de solo lectura en el espacio de nombres de cada proceso.
- Antes de empezar (19:03) y al terminar (19:20) se listó cada entrada (ruta, tamaño, fecha de modificación, tipo) de `local/cache/pipelines` (510.085 entradas, 26.295.426.235 bytes), `local/cache/shaders` (103.388; 4.843.494.418), `local/cache/images` (7), `local/mesa-cache` (74.142; 844.094.998), `local/vkd3d-cache` (3) y `local/data` (32): **los seis listados son idénticos** (`cache-guard.txt` tiene sus SHA-256).
- El prefix se usó (Wine escribe su registro al cerrar), no se recreó.
- No había `victory.exe` corriendo antes de ningún proceso (el script lo comprueba cada vez) ni quedó ninguno, ni `wineserver`, al terminar. Los `services.exe`/`winedevice.exe` que hay en la máquina son del 1 y 2 de diciembre, anteriores a esta medición, y no se tocaron.
- El repositorio quedó como estaba (`git status` limpio, mismo commit).

## Para repetir

La carpeta descartable `/tmp/opencode/isa/work` se borró al terminar (quedan en `/tmp/opencode/isa` los `.pso` del primer pase, `psos/`, y los listados de las cachés, `guard/`). Para rehacerla:

```
I=/tmp/opencode/isa; W=$I/work; X=/home/emilianolx/victorylinux/.scratch/victory-xmem
mkdir -p $W/cache/pipelines $W/cache/shaders $W/data $W/mesa-cache $W/vkd3d-cache $W/prefix-hold
cp $X/local/cache/pipelines/known-{shaders,pipelines}.bin $W/cache/pipelines/
python3 scripts/index.py && python3 scripts/select.py          # pipelines.tsv, selected.tsv (leen targets.tsv de $I)
scripts/one.sh 0 $I/primer.log                                 # deja hecho el cebador
scripts/campaign.sh $I/selected.tsv <raw> $I/psos              # primer pase
scripts/campaign.sh $I/selected.tsv <raw-asm> $I/psos-asm RADV_DEBUG=shaderstats,asm,vs,gs,ps,mesh,cs
python3 scripts/parse.py <raw> $I/psos $I/blocks.tsv && python3 scripts/asm.py <raw-asm> $I/asm.tsv && python3 scripts/build.py
```

## Tablas

### Shaders objetivo por familia

| grupo | shaders | Σ console_instr | Σ final_instr | final/consola | Σ final sin s_delay_alu | sin s_delay_alu/consola | Σ code size (bytes) | final/consola ponderada por eventos | ídem sin s_delay_alu |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| shadows | 9 | 5,544 | 19,683 | 3.55 | 17,018 | 3.07 | 98,992 | 3.40 | 2.91 |
| geom_mesh | 11 | 10,213 | 40,257 | 3.94 | 34,869 | 3.41 | 206,128 | 3.99 | 3.45 |
| other | 9 | 8,220 | 24,993 | 3.04 | 21,886 | 2.66 | 124,896 | 3.01 | 2.64 |
| lights | 5 | 1,741 | 4,263 | 2.45 | 3,724 | 2.14 | 23,936 | 3.96 | 3.38 |
| rt_vbuffer | 14 | 223,947 | 903,318 | 4.03 | 780,166 | 3.48 | 5,245,864 | 4.00 | 3.46 |
| characters_cs | 5 | 15,933 | 34,495 | 2.17 | 30,650 | 1.92 | 192,796 | 2.24 | 1.99 |
| post | 5 | 538 | 2,602 | 4.84 | 2,218 | 4.12 | 12,728 | 4.95 | 4.21 |
| geom_skinned | 5 | 522 | 2,929 | 5.61 | 2,532 | 4.85 | 14,076 | 4.59 | 3.94 |
| hair | 5 | 9,477 | 18,162 | 1.92 | 15,697 | 1.66 | 99,672 | 2.27 | 1.95 |
| indirect_light | 5 | 102,434 | 75,098 | 0.73 | 65,734 | 0.64 | 400,728 | 1.11 | 0.97 |
| **todos** | 73 | 378,569 | 1,125,800 | 2.97 | 974,494 | 2.57 | 6,419,816 | 3.66 | 3.17 |
| indirect_light sin `b538852f58c99307` | 4 | 16,953 | 57,414 | 3.39 | 50,477 | 2.98 | 316,664 | 3.37 | 2.96 |
| todos sin `b538852f58c99307` | 72 | 293,088 | 1,108,116 | 3.78 | 959,237 | 3.27 | 6,335,752 | 3.79 | 3.28 |
| todos sin rt_vbuffer ni `b538852f58c99307` | 58 | 69,141 | 204,798 | 2.96 | 179,071 | 2.59 | 1,089,888 | 3.41 | 2.95 |

Razón final/consola por shader objetivo (sin sumar): mediana 3.84, media geométrica 3.57, mínimo 0.21, máximo 9.35; cuartiles 3.22 y 4.17.

### Shaders objetivo por etapa

| grupo | shaders | Σ console_instr | Σ final_instr | final/consola | Σ final sin s_delay_alu | sin s_delay_alu/consola | Σ code size (bytes) | final/consola ponderada por eventos | ídem sin s_delay_alu |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| mesh | 24 | 20,338 | 75,755 | 3.72 | 65,735 | 3.23 | 384,796 | 3.65 | 3.16 |
| vertex | 11 | 1,903 | 7,336 | 3.85 | 6,342 | 3.33 | 35,596 | 3.56 | 3.06 |
| compute | 38 | 356,328 | 1,042,709 | 2.93 | 902,417 | 2.53 | 5,999,424 | 3.67 | 3.17 |

### Pixel shaders acompañantes (sin los que RADV deja en `s_endpgm`), por familia del objetivo que acompañan

| grupo | shaders | Σ console_instr | Σ final_instr | final/consola | Σ final sin s_delay_alu | sin s_delay_alu/consola | Σ code size (bytes) |
|---|---:|---:|---:|---:|---:|---:|---:|
| geom_mesh | 10 | 11,005 | 40,433 | 3.67 | 35,348 | 3.21 | 207,524 |
| geom_skinned | 6 | 492 | 1,924 | 3.91 | 1,649 | 3.35 | 9,564 |
| hair | 1 | 24 | 104 | 4.33 | 86 | 3.58 | 532 |
| lights | 65 | 296,066 | 787,957 | 2.66 | 695,787 | 2.35 | 4,004,416 |
| other | 37 | 59,545 | 215,392 | 3.62 | 183,979 | 3.09 | 1,087,004 |
| shadows | 2 | 79 | 689 | 8.72 | 573 | 7.25 | 3,344 |
| **todos** | 121 | 367,211 | 1,046,499 | 2.85 | 917,422 | 2.50 | 5,312,384 |

Razón por pixel shader (sin sumar): mediana 2.89, media geométrica 3.26, mínimo 2.15, máximo 14.14.

### Pixel shaders acompañantes: solo los del pipeline representativo de cada objetivo

| grupo | shaders | Σ console_instr | Σ final_instr | final/consola | Σ final sin s_delay_alu | sin s_delay_alu/consola | Σ code size (bytes) |
|---|---:|---:|---:|---:|---:|---:|---:|
| geom_mesh | 9 | 10,245 | 37,433 | 3.65 | 32,738 | 3.20 | 192,312 |
| geom_skinned | 5 | 453 | 1,705 | 3.76 | 1,462 | 3.23 | 8,484 |
| hair | 1 | 24 | 104 | 4.33 | 86 | 3.58 | 532 |
| lights | 3 | 5,035 | 14,742 | 2.93 | 12,944 | 2.57 | 73,792 |
| other | 6 | 20,829 | 71,617 | 3.44 | 62,761 | 3.01 | 377,044 |
| shadows | 2 | 79 | 689 | 8.72 | 573 | 7.25 | 3,344 |
| **todos** | 26 | 36,665 | 126,290 | 3.44 | 110,564 | 3.02 | 655,508 |

### Los 10 objetivos con mayor razón

| dxil_hash | etapa | nombre | familia | eventos | console_instr | ir_total | final_instr | code size | s_delay_alu | final/consola | sin s_delay_alu/consola |
|---|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `43ae3b9e9f9d6ad7` | vertex | VS_Transform_f018903c | geom_skinned | 3 | 40 | 134 | 374 | 1820 | 48 | 9.350 | 8.150 |
| `88eafdd2db4074c3` | vertex | VS_Transform_a271fabf | geom_skinned | 3 | 40 | 134 | 369 | 1792 | 48 | 9.225 | 8.025 |
| `b7c6d01e37800d6d` | vertex | VS_Transform_ffbfd9e9 | geom_skinned | 3 | 40 | 134 | 342 | 1656 | 45 | 8.550 | 7.425 |
| `9146291b38ea9ce1` | compute | CS_BatchCullInitArgs_1a720ef8 | other | 119 | 11 | 15 | 92 | 476 | 12 | 8.364 | 7.273 |
| `5503f628fa7c8ac4` | vertex | VS_TiledHairBlur_9394f6e4 | lights | 6 | 30 | 54 | 209 | 1024 | 31 | 6.967 | 5.933 |
| `823508a887296d8f` | compute | CS_DepthPyramid1_e4231698 | post | 8 | 24 | 56 | 164 | 824 | 31 | 6.833 | 5.542 |
| `754e38ca2378a43e` | compute | CS_Texture2DMipmap4_RG_51c43f7c | post | 12 | 86 | 221 | 535 | 2704 | 86 | 6.221 | 5.221 |
| `88994c3496045f51` | compute | CS_Texture2DMipmap3_RGBA_991bcc7b | post | 12 | 86 | 267 | 496 | 2404 | 75 | 5.767 | 4.895 |
| `1e61dc123e93a748` | vertex | VS_TransformMap_56ce5687 | geom_skinned | 6 | 68 | 168 | 379 | 1848 | 47 | 5.574 | 4.882 |
| `84f26a52a0d16172` | mesh | MS_VS_TransformD_062b2704 | geom_mesh | 58 | 380 | 1209 | 2002 | 9900 | 286 | 5.268 | 4.516 |

### Los 10 objetivos con menor razón

| dxil_hash | etapa | nombre | familia | eventos | console_instr | ir_total | final_instr | code size | s_delay_alu | final/consola | sin s_delay_alu/consola |
|---|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `b538852f58c99307` | compute | CS_ScreenProbes_ActivateProbes_9083c094 | indirect_light | 3 | 85481 | 10929 | 17684 | 84064 | 2427 | 0.207 | 0.178 |
| `0a5d4f9047b3dce4` | compute | CS_IrradianceCache_IntegrateIrradianceSH_cb05754f | indirect_light | 6 | 1862 | 4744 | 3014 | 17724 | 322 | 1.619 | 1.446 |
| `78c04f8d197a2904` | compute | CS_AmbientMapSkyClassified32_5f10d278 | lights | 3 | 1035 | 3230 | 1852 | 11572 | 167 | 1.789 | 1.628 |
| `8080af82aaac33df` | compute | CS_InterpolateStrands_94d04887 | hair | 3 | 2587 | 5464 | 4645 | 25760 | 631 | 1.796 | 1.552 |
| `098fc28e44347a00` | compute | CS_InterpolateStrands_94d04887 | hair | 3 | 2221 | 4914 | 3993 | 21444 | 597 | 1.798 | 1.529 |
| `dd24ff46af3ae6ee` | compute | CSComputeSkinningPedVelocity_1c34db0a | characters_cs | 11 | 6975 | 11897 | 13001 | 73988 | 1501 | 1.864 | 1.649 |
| `010a50ce68d02c16` | compute | CS_InterpolateStrands_94d04887 | hair | 3 | 2257 | 4798 | 4224 | 23736 | 546 | 1.872 | 1.630 |
| `9aa3629668b8e7ab` | compute | CS_InterpolateStrands_94d04887 | hair | 3 | 2182 | 4716 | 4305 | 23960 | 547 | 1.973 | 1.722 |
| `4518151afe8c6c09` | compute | CSComputeSkinningSecMotionVelocity_1c34db0a | characters_cs | 13 | 2189 | 4503 | 5051 | 28268 | 552 | 2.307 | 2.055 |
| `a1d865bdfb3559eb` | compute | CS_PedStandardSkinning_3_15f19d85 | characters_cs | 9 | 4053 | 8801 | 9380 | 51772 | 1005 | 2.314 | 2.066 |

### Todos los objetivos

| dxil_hash | etapa | nombre | familia | eventos | console_instr | ir_total | final_instr | code size | s_delay_alu | final/consola | sin s_delay_alu/consola |
|---|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `9b71eab7691c71b8` | mesh | MS_VS_CascadeShadows_drawTexture_65459485 | shadows | 749 | 382 | 869 | 1217 | 5860 | 182 | 3.186 | 2.709 |
| `1d7b30217b395cd8` | vertex | VS_TiledLighting_fbbe4c3c | lights | 512 | 165 | 215 | 675 | 3424 | 99 | 4.091 | 3.491 |
| `eea21ef295437d8e` | mesh | MS_VS_CascadeShadows_drawTexture_028a2928 | shadows | 267 | 369 | 754 | 1217 | 5860 | 182 | 3.298 | 2.805 |
| `68104244ed09848e` | mesh | MS_VS_TransformD_c5fd36bb | geom_mesh | 234 | 505 | 1344 | 2115 | 10524 | 294 | 4.188 | 3.606 |
| `4134a7f2bded08ae` | mesh | MS_VS_CascadeShadows_PedTransformPreSkinD_272c6db9 | shadows | 189 | 233 | 415 | 910 | 4344 | 132 | 3.906 | 3.339 |
| `0da3e39c2e8d3810` | mesh | MS_VS_TransformD_c5fd36bb | geom_mesh | 160 | 560 | 1547 | 2368 | 11812 | 333 | 4.229 | 3.634 |
| `a459a9fcc203bda9` | mesh | MS_VS_CascadeShadows_drawTexture_ec5590fc | shadows | 156 | 233 | 648 | 855 | 4392 | 123 | 3.670 | 3.142 |
| `9146291b38ea9ce1` | compute | CS_BatchCullInitArgs_1a720ef8 | other | 119 | 11 | 15 | 92 | 476 | 12 | 8.364 | 7.273 |
| `8c8f0165ddd5199d` | mesh | MSR_VS_TransformSkin_dc8b9b7f | other | 112 | 1184 | 3059 | 3862 | 19304 | 469 | 3.262 | 2.866 |
| `172b41131a67e744` | mesh | MS_VS_Transform_4dbafe93 | geom_mesh | 97 | 579 | 1954 | 2347 | 11980 | 315 | 4.054 | 3.509 |
| `03ffbde4886f14eb` | mesh | MSNC_VS_CascadeShadows_drawskinnedTexture_a14f0f80 | shadows | 92 | 470 | 1272 | 1651 | 7948 | 224 | 3.513 | 3.036 |
| `3b471c122be79b3e` | compute | CS_BatchCullMeshlets_445ed429 | other | 69 | 2031 | 5112 | 4711 | 23356 | 566 | 2.320 | 2.041 |
| `ed734c953c0eac78` | vertex | ptfx_VS_aba1527f | other | 67 | 843 | 1861 | 2080 | 10120 | 249 | 2.467 | 2.172 |
| `6bd8a3b8bdc85377` | mesh | MS_VS_Transform_PositionOnly_4dbafe93 | geom_mesh | 63 | 204 | 401 | 742 | 3684 | 105 | 3.637 | 3.123 |
| `3b408d7e675fddc5` | mesh | MSR_VS_TransformSkin_dc8b9b7f | other | 63 | 1214 | 3161 | 3974 | 19940 | 484 | 3.273 | 2.875 |
| `df4b2c7798c14c90` | mesh | MS_VS_TransformTerrainNormalTint_e74ae427 | geom_mesh | 61 | 3715 | 9144 | 13521 | 70772 | 1785 | 3.640 | 3.159 |
| `1dec828f0954b4dd` | mesh | MS_VS_Transform_PositionOnly_8d8b5e7b | geom_mesh | 60 | 205 | 417 | 764 | 3788 | 107 | 3.727 | 3.205 |
| `a6a6702e5c2a8ba9` | mesh | MS_VS_TransformTerrainNormalTint_e74ae427 | geom_mesh | 60 | 2415 | 6224 | 9856 | 50928 | 1253 | 4.081 | 3.562 |
| `8f690b0f5dbbce02` | mesh | MS_VS_TransformD_8f670aab | geom_mesh | 58 | 666 | 1550 | 2486 | 12340 | 335 | 3.733 | 3.230 |
| `84f26a52a0d16172` | mesh | MS_VS_TransformD_062b2704 | geom_mesh | 58 | 380 | 1209 | 2002 | 9900 | 286 | 5.268 | 4.516 |
| `bfd2b49680646a86` | mesh | MS_VS_CascadeShadows_PedTransformPreSkinD_c3cef4f3 | shadows | 58 | 260 | 534 | 992 | 4780 | 146 | 3.815 | 3.254 |
| `9f017d9011377efa` | compute | CS_BatchCullPreSkinnedMeshlets_b589f3cd | other | 53 | 742 | 2156 | 2250 | 11048 | 309 | 3.032 | 2.616 |
| `c7ede3ef60c9fa72` | mesh | MSR_VS_TransformSkin_AlphaPrepass_dc8b9b7f | other | 53 | 1319 | 3462 | 4312 | 21536 | 512 | 3.269 | 2.881 |
| `c962201cddbdd7dd` | mesh | MS_VS_TransformD_c5fd36bb | geom_mesh | 52 | 465 | 1203 | 1881 | 9408 | 263 | 4.045 | 3.480 |
| `0689ff63c4110813` | mesh | MSNC_VS_CascadeShadows_drawskinnedTexture_a14f0f80 | shadows | 50 | 2947 | 7451 | 10271 | 53508 | 1305 | 3.485 | 3.042 |
| `5bd72cc4c32177a3` | mesh | MS_VS_CascadeShadows_draw_65459485 | shadows | 49 | 204 | 400 | 740 | 3672 | 104 | 3.627 | 3.118 |
| `ba8d52f4ea1a1bac` | mesh | MS_VS_Transform_eb34a03f | geom_mesh | 48 | 519 | 1421 | 2175 | 10992 | 312 | 4.191 | 3.590 |
| `0a2ea81ca59d6510` | mesh | MSR_VS_TransformSkinD_DetailMapsOff_NoDeform_34f92402 | other | 45 | 864 | 2604 | 3667 | 18896 | 502 | 4.244 | 3.663 |
| `64d4028aed501536` | vertex | VS_EntityMask_FSTri_59544675 | other | 45 | 12 | 16 | 45 | 220 | 4 | 3.750 | 3.417 |
| `71c72cdaa13c0def` | mesh | MSR_VS_CascadeShadows_drawskinned_046a2d06 | shadows | 42 | 446 | 849 | 1830 | 8628 | 267 | 4.103 | 3.504 |
| `a5dcdb5ab74beaeb` | compute | CS_RaytracingResolve_a463d683 | rt_vbuffer | 36 | 17890 | 57831 | 68732 | 407852 | 9131 | 3.842 | 3.332 |
| `071749f385c35640` | compute | CS_RaytracingResolve_c2566347 | rt_vbuffer | 36 | 3572 | 8372 | 13247 | 71028 | 1978 | 3.709 | 3.155 |
| `3cf39f4495b908d0` | compute | CSComputeSkinningDefaultVelocity_1c34db0a | characters_cs | 31 | 1631 | 3343 | 4147 | 22980 | 433 | 2.543 | 2.277 |
| `10a136ae41a6065f` | vertex | VS_TransformPreSkin_VfxVBuffer_01a5f889 | geom_skinned | 30 | 334 | 642 | 1465 | 6960 | 209 | 4.386 | 3.760 |
| `2bf91065944bcff4` | compute | CS_RaytracingResolve_f1ab080b | rt_vbuffer | 27 | 18060 | 57385 | 69467 | 407396 | 9255 | 3.846 | 3.334 |
| `eaeb10a22b9d6d7d` | compute | CS_RaytracingResolve_ae7b7f3c | rt_vbuffer | 24 | 15277 | 50670 | 62082 | 361228 | 8271 | 4.064 | 3.522 |
| `3e7e04c03727b40c` | compute | CS_RaytracingResolve_ae7b7f3c | rt_vbuffer | 24 | 14101 | 47873 | 59600 | 344464 | 7914 | 4.227 | 3.665 |
| `643101624bd14159` | vertex | VS_HairStrandGeometry_6c733d35 | hair | 24 | 230 | 544 | 995 | 4772 | 144 | 4.326 | 3.700 |
| `7fb216a0c6dee3a9` | compute | CS_RaytracingResolve_b1139868 | rt_vbuffer | 18 | 19486 | 60668 | 80546 | 468756 | 11317 | 4.134 | 3.553 |
| `3b741eb770b99f1f` | compute | CS_RaytracingResolve_b1139868 | rt_vbuffer | 18 | 16141 | 50139 | 61830 | 354756 | 8505 | 3.831 | 3.304 |
| `dbdf9f9df42b2c69` | compute | CS_RaytracingResolve_a8cec51c | rt_vbuffer | 18 | 15774 | 49577 | 62794 | 360188 | 8631 | 3.981 | 3.434 |
| `1351f0efaa452416` | compute | CS_RaytracingResolve_b1139868 | rt_vbuffer | 18 | 15234 | 47850 | 60881 | 350204 | 8358 | 3.996 | 3.448 |
| `649850fad69f9228` | compute | CS_RaytracingResolve_b1139868 | rt_vbuffer | 18 | 14858 | 46611 | 59205 | 340220 | 8139 | 3.985 | 3.437 |
| `df1c34cb6d9dbcfa` | compute | CS_RaytracingResolve_b1139868 | rt_vbuffer | 18 | 13746 | 43951 | 56779 | 325248 | 7658 | 4.131 | 3.573 |
| `e06a21f3cea46973` | compute | CSComputeSkinningSlodPed_1c34db0a | characters_cs | 18 | 1085 | 2168 | 2916 | 15788 | 354 | 2.688 | 2.361 |
| `4518151afe8c6c09` | compute | CSComputeSkinningSecMotionVelocity_1c34db0a | characters_cs | 13 | 2189 | 4503 | 5051 | 28268 | 552 | 2.307 | 2.055 |
| `b7a7fb5ba5934a89` | compute | CS_RaytracingResolve_ae7b7f3c | rt_vbuffer | 12 | 19938 | 64565 | 82890 | 485076 | 11346 | 4.157 | 3.588 |
| `3a6594961b9247e7` | compute | CS_RaytracingResolve_ae7b7f3c | rt_vbuffer | 12 | 19936 | 64578 | 82774 | 485220 | 11331 | 4.152 | 3.584 |
| `efdb8133aabc37fe` | compute | CS_RaytracingResolve_ae7b7f3c | rt_vbuffer | 12 | 19934 | 64336 | 82491 | 484228 | 11318 | 4.138 | 3.570 |
| `88994c3496045f51` | compute | CS_Texture2DMipmap3_RGBA_991bcc7b | post | 12 | 86 | 267 | 496 | 2404 | 75 | 5.767 | 4.895 |
| `13dfdd3b1136e407` | compute | CS_Texture2DMipmap4_RGBA_c84bb738 | post | 12 | 122 | 360 | 615 | 3004 | 89 | 5.041 | 4.311 |
| `754e38ca2378a43e` | compute | CS_Texture2DMipmap4_RG_51c43f7c | post | 12 | 86 | 221 | 535 | 2704 | 86 | 6.221 | 5.221 |
| `24abbd85477b8da6` | vertex | VS_WaterResolveTiled_Variant_1cb4ed87 | lights | 12 | 101 | 145 | 403 | 1960 | 70 | 3.990 | 3.297 |
| `dd24ff46af3ae6ee` | compute | CSComputeSkinningPedVelocity_1c34db0a | characters_cs | 11 | 6975 | 11897 | 13001 | 73988 | 1501 | 1.864 | 1.649 |
| `a1d865bdfb3559eb` | compute | CS_PedStandardSkinning_3_15f19d85 | characters_cs | 9 | 4053 | 8801 | 9380 | 51772 | 1005 | 2.314 | 2.066 |
| `b208a056b297b48d` | compute | CS_GenerateNonPowerOfTwoAlongXYMips_fc908f05 | post | 9 | 220 | 604 | 792 | 3792 | 103 | 3.600 | 3.132 |
| `24da8a76ee9d2bda` | compute | CS_IrradianceCache_SpatialFilter_Separable_4e4e8408 | indirect_light | 9 | 484 | 1341 | 1227 | 6416 | 165 | 2.535 | 2.194 |
| `f41afb810c1e29c6` | compute | CS_GenerateShaderBins_Tiled_5ffbe164 | lights | 9 | 410 | 595 | 1124 | 5956 | 172 | 2.741 | 2.322 |
| `823508a887296d8f` | compute | CS_DepthPyramid1_e4231698 | post | 8 | 24 | 56 | 164 | 824 | 31 | 6.833 | 5.542 |
| `a53a7977fe762268` | compute | CS_IrradianceCache_Shade_823aad37 | indirect_light | 6 | 14426 | 50496 | 52467 | 289012 | 6338 | 3.637 | 3.198 |
| `0a5d4f9047b3dce4` | compute | CS_IrradianceCache_IntegrateIrradianceSH_cb05754f | indirect_light | 6 | 1862 | 4744 | 3014 | 17724 | 322 | 1.619 | 1.446 |
| `5503f628fa7c8ac4` | vertex | VS_TiledHairBlur_9394f6e4 | lights | 6 | 30 | 54 | 209 | 1024 | 31 | 6.967 | 5.933 |
| `1e61dc123e93a748` | vertex | VS_TransformMap_56ce5687 | geom_skinned | 6 | 68 | 168 | 379 | 1848 | 47 | 5.574 | 4.882 |
| `b538852f58c99307` | compute | CS_ScreenProbes_ActivateProbes_9083c094 | indirect_light | 3 | 85481 | 10929 | 17684 | 84064 | 2427 | 0.207 | 0.178 |
| `af702fa3ced4e6be` | compute | CS_ScreenProbes_DownsampleDepthCoordMinMaxBuffer_7f94607f | indirect_light | 3 | 181 | 311 | 706 | 3512 | 112 | 3.901 | 3.282 |
| `78c04f8d197a2904` | compute | CS_AmbientMapSkyClassified32_5f10d278 | lights | 3 | 1035 | 3230 | 1852 | 11572 | 167 | 1.789 | 1.628 |
| `9aa3629668b8e7ab` | compute | CS_InterpolateStrands_94d04887 | hair | 3 | 2182 | 4716 | 4305 | 23960 | 547 | 1.973 | 1.722 |
| `8080af82aaac33df` | compute | CS_InterpolateStrands_94d04887 | hair | 3 | 2587 | 5464 | 4645 | 25760 | 631 | 1.796 | 1.552 |
| `010a50ce68d02c16` | compute | CS_InterpolateStrands_94d04887 | hair | 3 | 2257 | 4798 | 4224 | 23736 | 546 | 1.872 | 1.630 |
| `098fc28e44347a00` | compute | CS_InterpolateStrands_94d04887 | hair | 3 | 2221 | 4914 | 3993 | 21444 | 597 | 1.798 | 1.529 |
| `88eafdd2db4074c3` | vertex | VS_Transform_a271fabf | geom_skinned | 3 | 40 | 134 | 369 | 1792 | 48 | 9.225 | 8.025 |
| `43ae3b9e9f9d6ad7` | vertex | VS_Transform_f018903c | geom_skinned | 3 | 40 | 134 | 374 | 1820 | 48 | 9.350 | 8.150 |
| `b7c6d01e37800d6d` | vertex | VS_Transform_ffbfd9e9 | geom_skinned | 3 | 40 | 134 | 342 | 1656 | 45 | 8.550 | 7.425 |

### Pixel shaders acompañantes: los 10 con mayor razón

| dxil_hash | etapa | nombre | familia | eventos | console_instr | ir_total | final_instr | code size | s_delay_alu | final/consola | sin s_delay_alu/consola |
|---|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `f79e8a2e8c379374` | pixel | PS_HairCopy_9394f6e4 | lights |  | 7 | 47 | 99 | 512 | 16 | 14.143 | 11.857 |
| `6a8c3c6d48f8e88e` | pixel | PS_CascadeShadows_texture_ec5590fc | shadows |  | 38 | 60 | 336 | 1628 | 55 | 8.842 | 7.395 |
| `3084ebdc38f9b9ec` | pixel | PS_CascadeShadows_texture_a14f0f80 | shadows |  | 41 | 69 | 353 | 1716 | 61 | 8.610 | 7.122 |
| `2b8d09f065b4908f` | pixel | PS_DrawRoundedMask_ffbfd9e9 | geom_skinned |  | 27 | 67 | 166 | 832 | 27 | 6.148 | 5.148 |
| `8048618c97ebcf51` | pixel | PS_DrawRoundedBorder_ffbfd9e9 | geom_skinned |  | 39 | 106 | 219 | 1080 | 32 | 5.615 | 4.795 |
| `48a8b21754bdd4c3` | pixel | ptfx_PS_aba1527f | other |  | 737 | 1863 | 3210 | 15724 | 503 | 4.355 | 3.673 |
| `36a260315fdaaeab` | pixel | ptfx_PS_nolocallights_aba1527f | other |  | 737 | 1863 | 3210 | 15724 | 503 | 4.355 | 3.673 |
| `1fc275e1f758fde5` | pixel | ptfx_PS_aba1527f | other |  | 737 | 1863 | 3210 | 15728 | 503 | 4.355 | 3.673 |
| `bf05ff89f149bb54` | pixel | ptfx_PS_nolocallights_aba1527f | other |  | 737 | 1863 | 3210 | 15728 | 503 | 4.355 | 3.673 |
| `f758c2f8e6b9b517` | pixel | PS_SmhCascadeShadow_6c733d35 | hair |  | 24 | 30 | 104 | 532 | 18 | 4.333 | 3.583 |

### Pixel shaders acompañantes: los 10 con menor razón

| dxil_hash | etapa | nombre | familia | eventos | console_instr | ir_total | final_instr | code size | s_delay_alu | final/consola | sin s_delay_alu/consola |
|---|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `fd940a43c740ed46` | pixel | TL_PS_PBR_MATERIAL_GLINTS_WETNESS_eeda3dd7 | lights |  | 6811 | 15609 | 14644 | 75904 | 1638 | 2.150 | 1.910 |
| `bc2a04b36a530fb6` | pixel | TL_PS_PBR_MATERIAL_CLEARCOAT_GLINTS_WETNESS_eeda3dd7 | lights |  | 7422 | 17056 | 16929 | 88612 | 1811 | 2.281 | 2.037 |
| `49e779574d6106dd` | pixel | TL_PS_PBR_MATERIAL_TERRAIN_GLINTS_TRANSLUCENCY_WETNESS_eeda3dd7 | lights |  | 7204 | 16537 | 16768 | 86832 | 1859 | 2.328 | 2.070 |
| `c01891759d6c4f2f` | pixel | TL_PS_NoDir_PBR_MATERIAL_GLINTS_WETNESS_eeda3dd7 | lights |  | 5147 | 11721 | 11989 | 61128 | 1365 | 2.329 | 2.064 |
| `5c0525c0cfb49a4c` | pixel | TL_PS_NoDir_PBR_MATERIAL_CLEARCOAT_GLINTS_WETNESS_eeda3dd7 | lights |  | 5658 | 12944 | 13383 | 68440 | 1448 | 2.365 | 2.109 |
| `ae6cafce2e785964` | pixel | TL_PS_PBR_MATERIAL_TERRAIN_GLINTS_WETNESS_eeda3dd7 | lights |  | 6955 | 15967 | 16459 | 84684 | 1860 | 2.366 | 2.099 |
| `c27a93c925d7e8ae` | pixel | TL_PS_NoDir_PBR_MATERIAL_TERRAIN_GLINTS_TRANSLUCENCY_WETNESS_eeda3dd7 | lights |  | 5515 | 12609 | 13381 | 69544 | 1514 | 2.426 | 2.152 |
| `80879448645a5770` | pixel | TL_PS_PBR_MATERIAL_CLEARCOAT_RADIAL_DIFFRACTION_WETNESS_eeda3dd7 | lights |  | 6087 | 14054 | 14890 | 76860 | 1734 | 2.446 | 2.161 |
| `ecdb5b426197607e` | pixel | TL_PS_PBR_MATERIAL_CLEARCOAT_DIFFRACTION_WETNESS_eeda3dd7 | lights |  | 6001 | 13905 | 14687 | 75248 | 1722 | 2.447 | 2.160 |
| `6f6b8d4baad18e0c` | pixel | TL_PS_NoDir_PBR_MATERIAL_TERRAIN_GLINTS_WETNESS_eeda3dd7 | lights |  | 5289 | 12072 | 13011 | 67608 | 1481 | 2.460 | 2.180 |

### Composición del código final (suma sobre los shaders objetivo, por familia)

| familia | final_instr | VALU | VOPD | SALU | VMEM | SMEM | Branches | Copies | s_delay_alu | s_waitcnt* | s_clause | s_nop | consola: total | valu | sop | smem | buffer+image | sopp |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| shadows | 19,683 | 5,348 | 0 | 8,927 | 348 | 1,026 | 219 | 2,216 | 2,665 | 918 | 185 | 0 | 5,544 | 3,321 | 1,322 | 398 | 197 | 258 |
| geom_mesh | 40,257 | 11,689 | 0 | 17,926 | 325 | 2,251 | 375 | 4,344 | 5,388 | 1,853 | 383 | 0 | 10,213 | 6,617 | 2,060 | 851 | 211 | 370 |
| other | 24,993 | 9,055 | 0 | 9,409 | 457 | 1,105 | 281 | 2,078 | 3,107 | 1,216 | 230 | 0 | 8,220 | 5,842 | 1,372 | 318 | 237 | 292 |
| lights | 4,263 | 1,515 | 0 | 1,681 | 28 | 137 | 32 | 354 | 539 | 156 | 35 | 1 | 1,741 | 1,258 | 227 | 42 | 28 | 34 |
| rt_vbuffer | 903,318 | 410,960 | 27,241 | 281,661 | 12,517 | 26,652 | 10,062 | 96,761 | 123,152 | 31,782 | 6,274 | 13 | 223,947 | 158,628 | 34,812 | 17,114 | 5,896 | 7,497 |
| characters_cs | 34,495 | 17,763 | 1,750 | 4,970 | 3,233 | 575 | 642 | 1,788 | 3,845 | 3,007 | 455 | 0 | 15,933 | 12,064 | 1,677 | 228 | 1,230 | 734 |
| post | 2,602 | 685 | 0 | 1,215 | 33 | 124 | 6 | 236 | 384 | 92 | 34 | 0 | 538 | 330 | 40 | 31 | 33 | 12 |
| geom_skinned | 2,929 | 434 | 0 | 1,579 | 49 | 242 | 49 | 280 | 397 | 119 | 36 | 0 | 522 | 322 | 72 | 46 | 25 | 40 |
| hair | 18,162 | 9,588 | 1,980 | 3,326 | 1,267 | 384 | 166 | 865 | 2,465 | 754 | 196 | 4 | 9,477 | 8,073 | 661 | 194 | 396 | 151 |
| indirect_light | 75,098 | 31,189 | 13 | 25,440 | 1,241 | 1,646 | 1,534 | 7,323 | 9,364 | 4,107 | 438 | 2 | 102,434 | 62,432 | 24,700 | 1,146 | 3,618 | 10,409 |
| **todos** | 1,125,800 | 498,226 | 30,984 | 356,134 | 19,498 | 34,142 | 13,366 | 116,245 | 151,306 | 44,004 | 8,266 | 20 | 378,569 | 258,887 | 66,943 | 20,368 | 11,871 | 19,797 |

### Las 25 instrucciones más frecuentes del código final (suma sobre los 73 objetivos, del listado de ACO)

| instrucción | veces | % |
|---|---:|---:|
| `s_delay_alu` | 151,306 | 13.4 |
| `v_cndmask_b32` | 92,509 | 8.2 |
| `v_readlane_b32_e64` | 76,743 | 6.8 |
| `v_writelane_b32_e64` | 68,665 | 6.1 |
| `s_mov_b32` | 55,880 | 5.0 |
| `s_and_b32` | 46,350 | 4.1 |
| `s_add_u32` | 43,009 | 3.8 |
| `s_waitcnt` | 35,391 | 3.1 |
| `s_cselect_b32` | 25,417 | 2.3 |
| `s_xor_b32` | 23,974 | 2.1 |
| `s_buffer_load_dword` | 21,863 | 1.9 |
| `s_mul_i32` | 18,369 | 1.6 |
| `v_mul_legacy_f32` | 17,425 | 1.5 |
| `v_add_u32` | 16,071 | 1.4 |
| `v_mul_f32` | 15,889 | 1.4 |
| `v_fmac_f32` | 14,608 | 1.3 |
| `s_andn2_b32` | 14,396 | 1.3 |
| `buffer_load_dword` | 13,706 | 1.2 |
| `s_cmpk_gt_u32` | 12,878 | 1.1 |
| `v_and_b32` | 12,681 | 1.1 |
| `s_lshl_b32` | 12,009 | 1.1 |
| `s_or_b32` | 11,940 | 1.1 |
| `s_cmp_eq_i32` | 11,025 | 1.0 |
| `v_fma_f32` | 10,911 | 1.0 |
| `s_cmp_lt_u32` | 10,838 | 1.0 |
| (total listado) | 1,126,425 | 100 |

### Objetivos medidos en más de un pipeline: cuánto cambia `final_instr` según el pipeline

| dxil_hash | nombre | pipelines | elegido | mín | mediana | máx |
|---|---|---:|---:|---:|---:|---:|
| `9b71eab7691c71b8` | MS_VS_CascadeShadows_drawTexture_65459485 | 2 | 1217 | 1217 | 1217 | 1217 |
| `1d7b30217b395cd8` | VS_TiledLighting_fbbe4c3c | 60 | 675 | 675 | 675 | 675 |
| `eea21ef295437d8e` | MS_VS_CascadeShadows_drawTexture_028a2928 | 6 | 1217 | 1217 | 1217 | 1217 |
| `68104244ed09848e` | MS_VS_TransformD_c5fd36bb | 2 | 2115 | 2115 | 2115 | 2115 |
| `4134a7f2bded08ae` | MS_VS_CascadeShadows_PedTransformPreSkinD_272c6db9 | 3 | 910 | 910 | 910 | 910 |
| `0da3e39c2e8d3810` | MS_VS_TransformD_c5fd36bb | 2 | 2368 | 2368 | 2368 | 2368 |
| `8c8f0165ddd5199d` | MSR_VS_TransformSkin_dc8b9b7f | 2 | 3862 | 3862 | 3862 | 3862 |
| `172b41131a67e744` | MS_VS_Transform_4dbafe93 | 2 | 2347 | 2347 | 2347 | 2347 |
| `03ffbde4886f14eb` | MSNC_VS_CascadeShadows_drawskinnedTexture_a14f0f80 | 2 | 1651 | 1651 | 1651 | 1651 |
| `ed734c953c0eac78` | ptfx_VS_aba1527f | 35 | 2080 | 1977 | 2026 | 2186 |
| `3b408d7e675fddc5` | MSR_VS_TransformSkin_dc8b9b7f | 2 | 3974 | 3974 | 3974 | 3974 |
| `8f690b0f5dbbce02` | MS_VS_TransformD_8f670aab | 4 | 2486 | 2167 | 2486 | 2486 |
| `84f26a52a0d16172` | MS_VS_TransformD_062b2704 | 3 | 2002 | 1598 | 2002 | 2002 |
| `bfd2b49680646a86` | MS_VS_CascadeShadows_PedTransformPreSkinD_c3cef4f3 | 3 | 992 | 992 | 992 | 992 |
| `c962201cddbdd7dd` | MS_VS_TransformD_c5fd36bb | 6 | 1881 | 1875 | 1881 | 1905 |
| `0689ff63c4110813` | MSNC_VS_CascadeShadows_drawskinnedTexture_a14f0f80 | 4 | 10271 | 10271 | 10271 | 10271 |
| `5bd72cc4c32177a3` | MS_VS_CascadeShadows_draw_65459485 | 4 | 740 | 740 | 740 | 740 |
| `ba8d52f4ea1a1bac` | MS_VS_Transform_eb34a03f | 3 | 2175 | 2175 | 2175 | 2175 |
| `0a2ea81ca59d6510` | MSR_VS_TransformSkinD_DetailMapsOff_NoDeform_34f92402 | 4 | 3667 | 3352 | 3509 | 3667 |
| `71c72cdaa13c0def` | MSR_VS_CascadeShadows_drawskinned_046a2d06 | 4 | 1830 | 1830 | 1830 | 1830 |
| `643101624bd14159` | VS_HairStrandGeometry_6c733d35 | 6 | 995 | 995 | 995 | 995 |
| `24abbd85477b8da6` | VS_WaterResolveTiled_Variant_1cb4ed87 | 4 | 403 | 403 | 403 | 403 |
| `5503f628fa7c8ac4` | VS_TiledHairBlur_9394f6e4 | 2 | 209 | 209 | 209 | 209 |
| `1e61dc123e93a748` | VS_TransformMap_56ce5687 | 2 | 379 | 379 | 379 | 379 |
| `b7c6d01e37800d6d` | VS_Transform_ffbfd9e9 | 2 | 342 | 342 | 355 | 369 |
