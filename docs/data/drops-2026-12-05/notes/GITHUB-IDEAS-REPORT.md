# Análisis RGP: caída de fps en el arresto de Lucía (y Vice City) frente a una referencia fluida

Capturas: `MESA_VK_TRACE=rgp` (RADV), RX 7700 XT (NAVI32), RGP 2.7.1.13. Un frame por captura.

## Cómo se sacaron los números (importante para leerlos)

RGP no trae CLI ni exportación: en `scripts/` y `utils/` solo hay setup y compiladores de shaders. Además, sus tablas copian de a una celda. Por eso combiné tres fuentes:

1. **GUI de RGP**: Frame summary, Barriers, Context rolls, Most expensive events, Pipelines y Wavefront occupancy, con capturas en `shots/`.
2. **Tabla completa de eventos**: puse "Most expensive events" en el rango 0–100 %, recorrí todas las páginas (`analysis/pager.sh`), las pasé por OCR con tesseract y las agregué (`analysis/ocrparse.py`, `analysis/cmp.py`). Cobertura: SLOW 7.172 de 7.327 eventos (98 %), REF2 4.782 de 4.871 (98 %), Vice City 14.017 de 14.867 (94 %). Los datos por evento están en `analysis/*-eventos-ocr.json`.
   - **Atención:** la columna "Duration" de RGP va del inicio al fin de cada evento y **los eventos se solapan** en la GPU. Por eso **Σdur no se puede sumar como tiempo de GPU**: sirve para comparar proporciones y costo por evento, no como "ms ocupados".
3. **Parser propio del `.rgp`** (`analysis/qet.py`, `qan.py`, `qgap.py`). Lee el chunk `QUEUE_EVENT_TIMINGS` que escribe RADV: para cada submit tiene el instante de envío en la CPU y el inicio y fin en la GPU, y además los waits y signals de semáforos de cada submit. Con eso medí la ocupación por cola sin solapes y analicé los huecos.
   - Para pasar del reloj de la CPU al de la GPU usé el chunk `CLOCK_CALIBRATION`. La latencia mínima CPU→GPU que sale es 95 µs, un valor razonable. Por eso confío en la conversión, con un margen de unas decenas de µs.
   - El ocioso total coincide con el "GPU idle" de RGP en SLOW: 6,4 ms contra 18,37 % × 35,25 ms = 6,48 ms.

## 0. Advertencias sobre las capturas

- **El frame que quedó en SLOW-arresto dura 35,25 ms (28,4 Hz), no 80 ms (12,5 fps).** El frame capturado no es el peor de la caída: RGP dispara sobre el frame siguiente y el trazado altera los tiempos. Aun así se ve bien la diferencia de carga respecto de REF2.
- **REF2 no es "50 fps" bajo el trazado.** Su frame en RGP dura 43,5 ms, aunque la GPU solo trabaja dentro de un tramo de 29,8 ms. El resto del frame es tiempo en que la CPU ya iba adelantada y la GPU no había arrancado.
- **El frame empieza con la cola vaciada:**
  - En **REF2 y Vice City, no**: la CPU va entre 10 y 40 ms adelantada y hay submits encolados desde antes del frame.
  - En **SLOW, sí, en parte**: la cola gráfica no recibe nada hasta los 2,52 ms. En ese tramo solo hay 6 submits chicos de `CopyBatch` en la cola de cómputo, y la GPU arranca cada uno en cuanto la CPU lo envía. Es ocio por CPU (sección 3), no el `QueueWaitIdle` de RADV.
- **`REF-fluido-59fps.rgp` está roto**: tiene solo 8 submits y 2,3 ms de trabajo (`analysis/` y `qet.py`). No lo usé.
- En Vice City los contadores SPM (caché y memoria) solo aparecen al final de un frame de 140 ms: el buffer de contadores no alcanzó. Instruction timing figura como "Detailed data unavailable" en las tres capturas.

## 1. Frame summary

| | SLOW-arresto | REF2 (fluido) | SLOW-vicecity |
|---|---:|---:|---:|
| Frame duration (RGP) | 35,25 ms (28,4 Hz) | 43,54 ms (23,0 Hz) | 170,58 ms (5,9 Hz) |
| GPU idle (RGP) | 18,37 % | 34,12 % | 70,79 % |
| Tramo con trabajo de GPU (QET: primer inicio → último fin) | 34,9 ms | 29,8 ms | 139,5 ms |
| **GPU ocupada, cola gráfica (unión de intervalos de submit, sin solapes)** | **28,26 ms** | **19,62 ms** | **40,36 ms** |
| Ocupada, cola de cómputo (q1) | 0,24 ms (8 submits) | 0,01 ms (1) | 0,45 ms (7) |
| Queue submissions (gráfica / cómputo) | 34 / 8 | 31 / 1 | 39 / 7 |
| Command buffers (gráfica / cómputo) | 270 / 8 | 265 / 1 | 285 / 7 |
| Waits / signals de semáforo | 6 / 9 | 4 / 7 | 5 / 10 |
| Eventos totales | 7.327 | 4.871 | 14.867 |
| Cola DMA/SDMA | no se usa | no se usa | no se usa |
| "Most expensive 5 % = X % del tiempo" | 45 % | 64 % | 62 % |

Desglose de eventos según el Frame summary de RGP:

| Evento | SLOW | REF2 | VC |
|---|---:|---:|---:|
| vkCmdPipelineBarrier | 1.532 | 1.430 | 2.636 |
| vkCmdDispatch | 1.446 | 1.066 | 3.628 |
| vkCmdDispatchIndirect | 1.006 | 790 | 1.345 |
| vkCmdDrawMeshTasksIndirectEXT | 1.238 | 445 | 2.876 |
| vkCmdDrawMeshTasksEXT | 427 | (en "Other") | 1.265 |
| vkCmdCopyBufferToImage | 551 | (en "Other", ~13) | 857 |
| vkCmdCopyImage | 470 | 497 | (en "Other") |
| vkCmdDrawIndirect / vkCmdDraw | (en "Other") | 263 / 130 | — / 930 |

**Diferencia de ocupación SLOW − REF2: +8,6 ms** (28,3 contra 19,6 ms). Es menos que los +16 ms medidos fuera de RGP, coherente con que el frame capturado no es el peor.

Capturas de pantalla: `shots/slow-arresto-frame-summary.png`, `shots/ref2-frame-summary.png`, `shots/vicecity-frame-summary.png`, `shots/*-system-activity.png`.

## 2. Eventos caros, barreras, context rolls y copias

### Barreras
- **SLOW**: las barreras ocupan **0,20 % del frame**. Hay 0,26 barreras por draw/dispatch y 6,31 eventos por cada barrera emitida. Producen 659 invalidaciones de caché y 107 flushes; solo hubo un `FULL` y algunos `CS` o `DMA` drain de menos de 2 µs (`shots/slow-arresto-barriers.png`).
- **Cantidad casi igual en las tres capturas**: 1.521 en SLOW, 1.426 en REF2 y 2.536 en VC, que tiene el doble de todo.
- **Las de los CopyBatch son pocas**: SLOW tiene 91 en la cola gráfica y 17 en la de cómputo, contra 81 en REF2. Su "work duration" suma unos 1,8 ms contra 1,5 ms en REF2, y es tiempo solapado.
- **Respuesta:** no hay una avalancha de transiciones de layout por las subidas. Las barreras no explican el tiempo extra.

### Context rolls (SLOW)
Hay 1.171 context rolls en 2.936 draws (2,5 draws por contexto, intensidad "Low"). Ninguno es totalmente redundante. Los cambios son sobre todo viewports y scissors (`shots/slow-arresto-context-rolls.png`). No es un factor.

### Copias / subidas de texturas (OCR, Σdur solapada)

| | SLOW | REF2 | VC |
|---|---:|---:|---:|
| Eventos de copia/blit | 1.063 | 546 | 1.401 |
| `CopyBufferToImage` en la cola de cómputo (q1, bloques `CopyBatch`) | 313 ev, Σ0,58 ms | 0 | 371 ev, Σ2,64 ms |
| `CopyBufferToImage` en la cola gráfica (`CopyBatch`) | 226 ev, Σ1,97 ms | 10 ev, Σ0,05 ms | 450 ev, Σ2,35 ms |
| `CopyImage` (`CopyBatch`) | 458 ev, Σ1,12 ms | 434 ev, Σ1,14 ms | 456 ev, Σ1,18 ms |
| **Σdur total de copias** | **3,95 ms** | **1,68 ms** | **6,53 ms** |
| Duración típica de una copia | mediana 1,7 µs, máx 54 µs | mediana 1,7 µs, máx 44 µs | mediana 1,9 µs, máx 108 µs |
| Σdur de copias / Σdur total | 2,6 % | 2,5 % | 1,5 % |

- **Las subidas sí aparecen en la caída**: hay unos 540 `CopyBufferToImage` en SLOW contra 13 en REF2. RADV las ejecuta con shaders: en la cola de cómputo como CS y en la gráfica con VS/FS.
- **Pero son baratísimas**: aunque no hubiera ningún solape, suman como máximo unos 2,3 ms más que REF2. En SLOW el máximo absoluto es 4 ms, alrededor del 14 % de la ocupación; lo realista es bastante menos.
- No encontré ningún `Dispatch` de detile ni de clear entre los eventos caros. Los dispatches sin marcador de shader que hay son del título (sección 4).

### Most expensive events
- **SLOW**: los más caros son un grupo de `vkCmdDrawMeshTasksEXT` de 640–677 µs cada uno (eventos 6676–6684, la misma RenderPass, MS `1f26207db33a835b`). Les siguen `Dispatch(60,34,1)` de 615 µs (`fsr4_model_v07_fp8_no_scale_postpass`) y varios `DrawMeshTasksIndirectEXT` de 450–580 µs (`shots/slow-arresto-most-expensive.png`).
- **REF2**: el mismo `fsr4 postpass` (609 µs), un `DrawMeshTasksIndirect` de 549 µs y varios dispatches de 440–540 µs.
- **VC**: los eventos más caros son unos **100 `vkCmdDispatch` diminutos** (de 1 a 39 grupos, CS con 144 VGPR) que **duran entre 1,0 y 1,9 ms cada uno**. Corren todos a la vez entre 32,1 y 35,2 ms, y la ocupación de waves de CS está en 75–80 % (`shots/vicecity-dispatches-largos*.png`). En ese tramo no hay datos SPM ni de instruction timing, así que no puedo decir si están limitados por memoria, son bucles de ALU o esperas activas.

## 3. Línea de tiempo: colas, huecos y semáforos

Datos del chunk QUEUE_EVENT_TIMINGS (`analysis/*-gaps.txt`). En la tabla, "CPU tarde" es la parte del hueco en que la GPU esperaba porque la CPU todavía no había enviado el siguiente submit (instante de envío + latencia mínima > fin del trabajo anterior). "Otros" es la parte del hueco en que el submit **ya estaba enviado** y aun así la GPU no lo arrancó.

| | SLOW | REF2 | VC |
|---|---:|---:|---:|
| Ocio inicial de la cola gráfica antes de su primer submit | 2,52 ms (solo `CopyBatch` en q1, enviados de a uno por la CPU) | 0 | 0 |
| Huecos > 150 µs en la cola gráfica | 7, total 3,89 ms | 12, total 10,0 ms | 20, total 98,6 ms |
| … por CPU tarde | ~1,31 ms | ~3,11 ms | ~1,52 ms |
| … con el submit ya enviado | ~2,59 ms | ~6,90 ms | **~97,1 ms** (huecos de 13,3, 17,2, 5,9, 5,2… ms) |
| Hueco más largo | 1,14 ms (CPU tarde) y 1,05 ms (submit enviado 1,2 ms antes) | 2,10 ms | 17,2 ms |

- **Patrón de los huecos con el submit ya enviado.** Todos, en las tres capturas, empiezan justo después de la misma secuencia en la cola gráfica:
  1. `SIGNAL semA`
  2. `SIGNAL semB`
  3. `WAIT semB` (la cola espera el semáforo que ella misma acaba de señalar; en vkd3d esto es un `ID3D12CommandQueue::Signal` seguido de `Wait` sobre un fence)
  4. el submit siguiente, que no arranca hasta mucho después.

  Ejemplos:
  - **SLOW**: hueco 5.852→6.395 µs, con el submit enviado a los 5.430 µs. Hueco 19.167→20.214 µs, con el submit enviado a los 19.013 µs. En los dos, el `WAIT` del semáforo `…372df0` se registró en la CPU **~1,3 ms antes** que el submit.
  - **VC**: un hueco de 13,3 ms con el submit enviado 39 ms antes, y otro de 17,2 ms con el submit enviado 20 ms antes.
- **No es "esperar a otra cola"**: en estos frames la cola de cómputo casi no tiene trabajo (0,24, 0,01 y 0,45 ms) y no está corriendo cuando aparecen los huecos. Las esperas entre colas existen, por ejemplo el primer submit gráfico de REF2 espera a q1, pero son de menos de 100 µs.
- **Qué queda como explicación más probable.** Si la GPU está ociosa, el submit ya está en el kernel y lo que espera es un semáforo que ningún trabajo de GPU del frame señala, entonces ese valor del timeline **lo señala la CPU** (`vkSignalSemaphore` o un fence de D3D12 señalado desde host). La otra opción es que lo señale algo fuera de lo trazado. RGP/SQTT **no registra los valores de los timeline semaphores ni los signals desde host**, así que con RGP no se puede confirmar cuál de los dos es. Lo que sí está demostrado es que esos huecos no los causa el costo de la GPU ni la falta de submits.
- **En SLOW el ocio es chico y sobre todo de CPU.** Son 2,5 ms iniciales más ~1,3 ms en los que la CPU envía tarde, y solo ~2,6 ms con este patrón. En REF2, aunque es la escena fluida, el patrón pesa más: 6,9 ms. **En Vice City domina el frame**: ~97 ms de 140.

Capturas de pantalla: `shots/slow-arresto-system-activity.png` (pila de QueueSubmit y Wait/Signal), `shots/slow-arresto-wavefront-occupancy.png` (ocio inicial y huecos a ~9 ms y ~19 ms), `shots/ref2-wavefront-occupancy.png` (hueco de 14,5→16,6 ms), `shots/vicecity-wavefront-occupancy.png`.

## 4. Comparación SLOW-arresto vs REF2 por tipo de trabajo

Del OCR de todos los eventos. Σdur está solapada y "prom" es la duración media por evento.

| categoría | n SLOW | Σdur SLOW (ms) | prom SLOW (µs) | n REF2 | Σdur REF2 (ms) | prom REF2 (µs) | Δ Σdur (ms) |
|---|---:|---:|---:|---:|---:|---:|---:|
| **draws mesh (MS/TS)** | **1.593** | **72,06** | **45,2** | 542 | 10,24 | 18,9 | **+61,82** |
| dispatch (CS) | 2.411 | 46,35 | 19,2 | 1.809 | 34,36 | 19,0 | +12,00 |
| draws VS clásicos | 535 | 29,02 | 54,2 | 418 | 21,83 | 52,2 | +7,20 |
| copias/blit | 1.063 | 3,95 | 3,7 | 546 | 1,68 | 3,1 | +2,27 |
| barreras | 1.521 | 0,19 | 0,1 | 1.426 | 0,18 | 0,1 | +0,01 |
| clears | 40 | 0,07 | 1,7 | 41 | 0,10 | 2,5 | −0,03 |
| TOTAL | 7.172 | 151,69 | | 4.782 | 68,39 | | |

Por tipo de llamada:
- **`DrawMeshTasksIndirect(EXT)`**: 1.185 eventos (Σ45,8 ms, media 38,7 µs) contra 437 (Σ7,6 ms, media 17,5 µs).
- **`DrawMeshTasksEXT`**: 408 eventos (Σ26,2 ms, media 64,3 µs) contra 105 (Σ2,6 ms, media 24,9 µs).
- **`Dispatch`**: 1.409 contra 1.036, con la misma media (29,5 contra 29,6 µs).
- **`DrawIndirect`**: 259 contra 259, con media 78 contra 74 µs.

La mediana de los draws mesh sube de 8,1 a 28,3 µs. En la cola gráfica hay 14 submits de más de 500 µs que suman 15,8 ms (los más largos: 2,11, 1,97, 1,72 y 1,55 ms), contra 9 que suman 10,3 ms en REF2.

Respuestas concretas:
- **¿Cuánto tiempo de GPU se va en copias o subidas?** Muy poco: Σ3,95 ms solapados contra 1,68 en REF2, o sea **≤ ~2,3 ms extra en el peor caso** y probablemente menos de 1 ms real. Cada copia tarda unos 2 µs.
- **¿Muchas barreras de layout por las subidas?** No. Hay 95 barreras más y cuestan 0,2 % del frame.
- **¿Ocio largo esperando semáforos de otra cola?** No es de otra cola: la cola de cómputo casi no trabaja. Hay ocio esperando semáforos *de la propia cola*, probablemente señalados desde la CPU (sección 3). En SLOW son ~2,6 ms; el resto del ocio es la CPU que envía tarde (~3,8 ms, contando el arranque).
- **¿El trabajo del título es más caro por evento?** **Sí, pero solo en los draws de mesh shaders**: hay 2,9 veces más eventos y cada uno cuesta 2,4 veces más (media 45 contra 19 µs). En cambio, los dispatches y los draws VS cuestan lo mismo por evento y solo crecen en cantidad (+600 dispatches).

## 5. Vice City (SLOW-vicecity, 8.800 draws)

- **La GPU está ocupada 40,4 ms dentro de un tramo de 139,5 ms**: 70,8 % ocioso según RGP. Unos **97 ms de ocio son huecos con el submit ya enviado** (CPU entre 10 y 40 ms adelantada), y todos van precedidos por el patrón `SIGNAL/SIGNAL/WAIT` de la sección 3. **Esta caída no la limita ni la GPU ni la CPU que envía: la limitan esperas de semáforo/fence.**
- **Trabajo** (Σdur, contra REF2):
  - dispatch: 4.702 eventos, Σ268 ms, media 57 µs, contra media 19 µs en REF2;
  - draws mesh: 3.829 eventos, Σ115 ms, media 30 µs;
  - copias: 1.401 eventos, Σ6,5 ms;
  - barreras: 2.536, Σ0,3 ms.
- **Lo anómalo son los dispatches**: 98 de ellos duran más de 1 ms (Σ141 ms) y otros 69 están entre 300 µs y 1 ms (Σ48 ms). Todos son dispatches diminutos de 1 a 39 grupos, entre los eventos 4.352 y 4.520, y corren a la vez entre 32 y 35 ms. Las copias son poco relevantes.

## Conclusión

1. **En qué gasta la GPU el tiempo extra en el arresto.** En este frame la diferencia es de +8,6 ms de GPU ocupada: 28,3 contra 19,6 ms. Casi toda viene de **más draws de mesh shaders, que además cuestan más cada uno**:
   - cantidad: 1.593 contra 542 eventos `DrawMeshTasks*`;
   - costo: media de 45 contra 19 µs y mediana de 28 contra 8 µs;
   - peso: aportan ~62 de los ~83 ms de Σdur extra.

   Le siguen unos 600 dispatches más, al mismo costo por evento (+12 ms de Σdur), y algo de draws VS (+7 ms). Las **subidas de texturas sí aparecen** (unos 540 `CopyBufferToImage` contra 13, en `CopyBatch` repartidos entre la cola de cómputo y la gráfica), pero **cuestan ~2 µs cada una y suman como mucho ~2 ms**. Las **barreras y transiciones de layout no cambian** y ocupan 0,2 % del frame. Es decir, la GPU no se pierde en copiar: renderiza más geometría con mesh shaders y cada draw es más pesado. En este frame la cantidad de draws sí creció: 2.128 draws de mesh y VS contra 960 según el OCR (RGP cuenta 2.936 draw calls en Context rolls).

2. **Por qué queda ociosa** (18 % en SLOW).
   - (a) **La CPU llega tarde**, unos 3,8 ms: la cola gráfica no recibe su primer submit hasta los 2,5 ms y, mientras tanto, la CPU envía de a uno 6 `CopyBatch` chicos a la cola de cómputo; hay otros ~1,3 ms en huecos donde el submit se envía tarde.
   - (b) **Esperas de semáforo/fence con el trabajo ya enviado**, ~2,6 ms. Siempre siguen al patrón `Signal(semA) Signal(semB) Wait(semB)` en la cola gráfica y no las explica ningún trabajo de GPU de otra cola; lo más probable es un fence que se señala desde la CPU.

   El mismo mecanismo (b) es **el problema dominante en Vice City**, con ~97 ms de 140 ms ociosos y la CPU muy adelantada. Hay que mirar qué fence espera el título tras cada `Signal`/`Wait` y quién lo señala desde host (cola de VIctory/vkd3d, fences de streaming).

3. **Lo que RGP no permite determinar.**
   - Los valores de los timeline semaphores y los signals desde host: (b) es una inferencia, no algo medido.
   - Los nombres de los shaders y el detalle por instrucción: "Detailed data unavailable".
   - Por qué los dispatches de 1–2 ms de Vice City son tan lentos: no hay SPM en ese tramo.
   - Un frame de 80 ms del arresto: el frame capturado fue uno de 35 ms.

## Archivos
- `shots/`: capturas de pantalla de RGP (slow-arresto-*, ref2-*, vicecity-*).
- `analysis/`:
  - `*-qet.txt`: cada submit con su envío en CPU, inicio/fin en GPU y latencia;
  - `*-gaps.txt`: huecos con los semáforos previos;
  - `*-eventos-por-tipo.txt` y `cmp-*.md`: agregados;
  - `*-eventos-ocr.json`: tabla completa de eventos;
  - scripts usados: `qet.py`, `qan.py`, `qgap.py`, `ocrparse.py`, `cmp.py`, `pager.sh`.
