# Texturas del título muestreadas en su lugar en RDNA3 (RX 7700 XT, GFX11)

Solo lectura, 4 dic 2026. Árbol: `.scratch/victory-xmem` (`40a0199`); Mesa 26.3.1 en `deps/mesa`; commit `f0ed7233` de LloydNicholson leído del repo desnudo `/tmp/opencode/gi/up.git`.

Etiquetas: **[L]** leído en código, **[C]** calculado aquí desde las tablas de addrlib (script `inplace-patterns.py`, salida en `inplace-patterns.out`), **[I]** inferencia.

---

## Veredicto: **depende del modo**

| Modo de la consola | ¿En su lugar en GFX11? | Por qué |
|---|---|---|
| **10 = `SW_64KB_D`**, BC (8 y 16 bytes por bloque), 2D, 1 slice | **Viable** | GFX11 tiene el modo para 2D. Su patrón dentro del bloque es **idéntico** al de la consola para elementos de 8 y 16 bytes [C]. No tiene XOR de pipes, así que no depende de la placa. La colocación de mips y de la cola de mips es el mismo código en addrlib GFX10 y GFX11 [L]. Requiere un parche de RADV de unas 20 líneas: `ac_surface` ya respeta `RADEON_SURF_FORCE_SWIZZLE_MODE` en GFX11. |
| **5 = `SW_4KB_S`**, BC, 2D | **No viable en su lugar** | GFX11 eliminó los modos `_S` para recursos 2D. No hay ningún patrón de GFX11 que coincida con el `4KB_S` de la consola para 8 o 16 bytes [C]. Sí hay un plan B barato, sin CPU (§2.4). |
| 6 = `SW_4KB_D`, BC | Viable (como el 10) | Patrón idéntico para 8 y 16 bytes [C]. |
| Elementos de 1, 2 o 4 bytes (no BC) en `_D` | No | GFX11 cambió la organización de los microbloques para esos tamaños [C]. |

**De qué depende:** del reparto de bytes entre el modo 10 y el modo 5 en `remap_mb`.
- En el código de Lloyd hay una advertencia: *"Most placed textures are `_S` and stop here"* (`in_place::candidate`).
- Además, en nuestro árbol una textura con `layout == 0` ("lo que elija la biblioteca") se toma como **`SW_4KB_S`** (`resource.rs:178`).
- Si la mayoría de los 30,5 MB/frame de re-mapeos cae en el modo 5, el muestreo en su lugar resuelve una parte chica.
- Hay que medirlo antes (§4, E0).

---

## 1. ¿Qué son los modos 5 y 10, y con qué parámetros los usa la consola?

- `crates/victory-formats/src/texture.rs:35-62` [L]: `Swizzle(u32)` es el "número de hardware (orden `ADDR_SW_*` de addrlib)".
  - **5 = `SW_4KB_S`**, **10 = `SW_64KB_D`**; 6 = `SW_4KB_D`, 9 = `SW_64KB_S`.
  - Coincide con `AddrSwizzleMode` de Mesa (`ADDR_SW_4KB_S = 5`, `ADDR_SW_64KB_D = 10`) y con el campo `SW_MODE` del descriptor de imagen.
- Origen del número (`crates/victory-gpu/src/resource.rs:160-196`) [L]: el campo `layout` del `D3D12_RESOURCE_DESC` del título es `0x100 | modo` (explícito), 1 lineal, o **0 = "lo que elija la biblioteca"**. Para el 0, VIctory usa `SW_4KB_S` en texturas 2D, `SW_64KB_Z_X` en profundidad y `SW_64KB_R_X` en render targets.
  - Así, el modo 10 viene de un `0x10a` explícito.
  - El modo 5 puede venir de un `0x105` explícito o del `layout == 0`, que en la práctica es lo más común [I].
- **XOR de pipe/bank:** ninguno de los dos es un modo `_X` ni `_T`.
  - `Swizzle::xor()` es `self.0 >= 16` (`texture.rs:84-88`).
  - Las tablas de patrones de VIctory guardan `pipes: None` para los modos sin XOR, "cuyos patrones valen para todas" las configuraciones (`texture.rs:140-150`).
  - En addrlib, las 75 filas de `GFX10_SW_64K_D_RBPLUS_PATINFO` (todas las combinaciones de pipes y packers × 5 tamaños de elemento) se reducen a **5 patrones distintos**, uno por tamaño de elemento, y lo mismo pasa con `4K_S` [C].
  - El `pipe_bank_xor` del layout se pasa como 0 (`Texture::for_gpu(.., pipes, 0)`, `resource.rs:183-195`).
- **Pipes de la consola** (`texture.rs:100-117`): Series X 32 pipes / 8 packers; Series S 8 / 4. **Para los modos 5 y 10 no importa** cuántos pipes tenga Navi32: solo afectan a los modos `_X`/`_T`.
  - Si alguna vez se quisiera un modo `_X`, habría que comparar `GB_ADDR_CONFIG`: más adelante, `AMD_DEBUG=info vulkaninfo` imprime el de la placa. No lo corrí.
- **`pipe_aligned` y `rb_aligned`:** son banderas de metadatos (DCC, HTILE, CMASK), no del layout de los texels. Una textura de muestreo sin DCC no las usa. La imagen host debe crearse con `DISABLE_DCC` y `NO_HTILE`.

## 2. ¿RDNA3 (GFX11) tiene esos modos con el mismo layout de bytes?

### 2.1 Qué modos acepta GFX11 para 2D [L]
`deps/mesa/src/amd/addrlib/src/gfx11/gfx11addrlib.h:58-135`:
- `Gfx11Rsrc2dSwModeMask = Linear | Display(_D) | Z | Render`. **Los modos Standard (`_S`) solo están en `Gfx11Rsrc3dSwModeMask`.**
- `Gfx11Lib::GetSwizzlePatternInfo` (`gfx11addrlib.cpp`): la rama 2D de bloques de 4 KB solo acepta `ADDR_SW_4KB_D`/`_D_X`, y la de 64 KB acepta `Z/R_X` y `ADDR_SW_64KB_D`/`_D_X`/`_D_T`. Para `4KB_S` en 2D no hay patrón.
- `ac_surface.c:847-850`: *"GFX11 has new microblock organization. No S modes for 2D."*

### 2.2 Comparación de patrones de bit, consola GFX10.3 (RB+) contra GFX11 [C]
`inplace-patterns.py` arma, para cada modo y tamaño de elemento, la lista de bits de dirección dentro del bloque (`NIBBLE01..4` indexadas por `PATINFO`) de `gfx10SwizzlePattern.h` y `gfx11SwizzlePattern.h`:

| Modo | 1 B | 2 B | 4 B | **8 B (BC1, BC4)** | **16 B (BC2, BC3, BC5, BC6H, BC7)** |
|---|---|---|---|---|---|
| `SW_64KB_D` (10): GFX10 RB+ contra GFX11 | distinto | distinto | distinto | **idéntico** | **idéntico** |
| `SW_4KB_D` (6): GFX10 RB+ contra GFX11 | distinto | distinto | distinto | **idéntico** | **idéntico** |
| `SW_4KB_S` (5): GFX10 RB+ contra cualquier patrón de GFX11 | — | — | — | **ninguno coincide** | **ninguno coincide** |

- Las diferencias en 1/2/4 B están en los bits 2–7: es la "nueva organización de microbloques".
- Para 8 y 16 B, las 16 posiciones de bit de `64KB_D` son las mismas, por ejemplo con 16 B: `0 0 0 0 X0 Y0 X1 Y1 Y2 X2 Y3 X3 Y4 X4 Y5 X5`.
- Mesa lo confirma desde otro ángulo (`ac_surface.c:955-958`): el modificador `TILE_VER_GFX11 | 64K_D` "es idéntico a GFX12_64K_2D". Lloyd verificó con una sonda en la placa que GFX12 `64KB_2D` = consola `SW_64KB_D` para BC.
  - La cadena consola GFX10.3 `64KB_D` = GFX11 `64KB_D` = GFX12 `64KB_2D` es consistente para elementos de 8 y 16 B.
- **El modo 5 contra el 6 en la consola** (8 B: `X0 Y0 Y1 X1 X2 Y2` contra `X0 Y0 X1 X2 Y1 Y2`; 16 B: `Y0 Y1 X0 X1` contra `X0 Y0 X1 Y1`): difieren **solo en los bits 4–7**, es decir, dentro de cada microbloque de 256 bytes. Del bit 8 en adelante son iguales. Esto da el plan B de §2.4.

### 2.3 Mips y cola de mips [L]
Comparé el cuerpo de las funciones de `gfx10addrlib.cpp` contra `gfx11addrlib.cpp`, normalizando el nombre de la clase:
- `GetMaxNumMipsInTail`, `HwlComputeSurfaceInfoTiled` y `HwlComputeSurfaceAddrFromCoordTiled`: **idénticas**.
- `ComputeSurfaceInfoMacroTiled`: difiere solo en el arreglo de HTILE para modos Z (`dsMipmapHtileFix`), en `numFrags` → `numSamples` y en cómo informa `depth` de los mips 3D. Para 2D color, la colocación de mips y de la cola es la misma.
- `ComputeSurfaceAddrFromCoordMacroTiled`: solo cambia `numFrags` → `numSamples`.
- VIctory saca la colocación de mips de las mismas funciones de GFX10 (`texture.rs:10-18`), así que el tamaño y los offsets de la cadena deberían coincidir con lo que calcula RADV en GFX11. Lloyd controla exactamente eso en tiempo de ejecución: rechaza la textura si `vkGetImageMemoryRequirements.size != tamaño de consola`.

### 2.4 Plan B para el modo 5 (no es en su lugar, pero sin CPU) [I]
Como `4KB_S` y `4KB_D` solo difieren dentro de 256 B, una copia en GPU que permute los elementos dentro de cada microbloque convierte la textura del título a una imagen host `SW_4KB_D` forzada, con los mismos offsets de bloque y de mip.
- No hace falta destilar con tablas: es un dispatch trivial que lee el espejo UM y escribe por el alias de la imagen.
- Sigue habiendo copia y detección de cambios, pero sale todo el trabajo de CPU: hash, detile y subida.
- Es una variante muy simple del "detile en GPU" de `STRUCTURAL.md` §2.

## 3. Qué hizo exactamente `f0ed7233`, y qué tenemos nosotros

### 3.1 `f0ed7233` (LloydNicholson, 4 dic) [L]
- **`patches/mesa.patch`, `radv_image.c`:** `radv_um_force_swizzle()`, llamado después de `radv_image_reset_layout` y antes de `radv_surface_init`.
  - Si `create_flags` tiene `VK_IMAGE_CREATE_FORCE_4KB_2D_BIT_RADV` (`0x2000_0000`) o `..._64KB_2D_BIT_RADV` (`0x4000_0000`), y `gfx_level >= GFX12`, agrega `RADEON_SURF_FORCE_SWIZZLE_MODE | DISABLE_DCC | NO_HTILE | NO_FMASK | SHAREABLE` (el comentario aclara: `SHAREABLE` = sin XOR de pipe/bank) y fija `swizzle_mode = ADDR3_64KB_2D` o `ADDR3_4KB_2D`.
  - **Solo GFX12 porque** los modos que fuerza son los de addrlib3 (`ADDR3_*`, la numeración de GFX12) y porque su placa es RDNA4 (su sonda es `gfx12_probe.rs`). No dice que GFX11 no sirva. En GFX11 el equivalente es simplemente `ADDR_SW_64KB_D` (10) o `ADDR_SW_4KB_D` (6).
- **`crates/victory-formats/src/in_place.rs`** (297 líneas):
  - `candidate(desc)`: 2D, `layout` `0x106` o `0x10a`, formato BC, 1 slice, sin MSAA, sin flags de escritura;
  - `pick()`: modo forzado, `VkFormat`, formato typeless DXGI, mips, tamaño y alineación de consola;
  - tabla DXGI BC → `VkFormat`.
  - Rechaza `_S` y `layout == 0`.
- **`crates/victory-gpu/src/tex_in_place.rs`** (368 líneas, `VICTORY_TEX_IN_PLACE=1`). Para cada textura candidata:
  1. Obtiene `VkDevice` y vtables de vkd3d con `ID3D12DeviceExt::GetVulkanHandles` y `ID3D12DXVKInteropDevice3`.
  2. Busca el heap espejo UM con `um::heap_at(address, size)`, una función nueva que devuelve el heap del espejo de 2 GiB y el offset de la dirección.
  3. `GetVulkanHeapInfo(heap)` → `VkDeviceMemory` y offset.
  4. `vkCreateImage` 2D BC con `CREATE_MUTABLE_FORMAT | force_flag`, `TILING_OPTIMAL`, `SAMPLED | TRANSFER_SRC`.
  5. Controla que `req.size == tamaño de consola`, la alineación y que el tipo de memoria sirva, y hace `vkBindImageMemory(memory, heap_offset + offset)`.
  6. `ID3D12DeviceExt1::CreateResourceFromBorrowedHandle` → `ID3D12Resource`. Se cachea por (dirección, descriptor) como `Texture`, `Refused` o `Later` (si no está todo en la tarjeta, reintenta el frame siguiente).
  - No lo hace si la textura recibió copias de GPU host (`texture::has_copy_origin`, por `PLACED_COPIED`).
- **`descriptor.rs` y `descriptor/host.rs`:** `in_place_srv()` arma la vista sobre el recurso en su lugar: "made now, never queued, never waits". `IN_PLACE_COPIED` cuenta las copias host pedidas para texturas en su lugar, y debe quedar en 0.
- **No publica mediciones**: está apagado ("tried, kept for later work").

### 3.2 Nuestro árbol
- `crates/victory-gpu/src/inplace.rs` [L] solo coloca **buffers** sobre memoria del título. Su cabecera dice que, por la vía D3D12 (`OpenExistingHeapFromAddress*`), *"A texture must be row-major with one level. Tile mappings into such a heap are refused and REMOVE THE DEVICE"*. **No se puede extender por D3D12**: hay que ir por Vulkan directo, como Lloyd.
- Lo que ya existe y sirve:
  - Los espejos UM: `um.rs` `mirror_piece`, un heap por zona de 2 GiB (`STRIDE`, `CHUNK = 0xf000_0000`), guardado en `MIRROR_HEAP`.
  - `mirrored(chunk)`, que devuelve el heap.
  - `inplace::open`/`place`.
  - En vkd3d, las dos interfaces necesarias: `ID3D12DXVKInteropDevice3::GetVulkanHeapInfo` y `ID3D12DeviceExt1::CreateResourceFromBorrowedHandle` (`deps/vkd3d/include/vkd3d_device_vkd3d_ext.idl:101-132`).
  - Cada re-mapeo del título (`CopyPageMappings`/`XMemMapPhysicalPages`) ya cambia lo que la GPU ve en esa VA del espejo, a través de los alias de RADV UM. Una imagen ligada ahí **ve el re-mapeo sin hacer nada más**, que es justamente lo que buscamos.

### 3.3 Qué haría falta
**RADV** (alternativas):
- **(a) Recomendada.** El parche de Lloyd con dos cambios: aceptar `GFX10_3 <= gfx_level < GFX12` y usar `ADDR_SW_64KB_D`/`ADDR_SW_4KB_D` en esas generaciones (y `ADDR3_*` en GFX12).
  - `ac_surface.c:3221-3223` ya toma `surf->u.gfx9.swizzle_mode` cuando está `FORCE_SWIZZLE_MODE` (rama gfx9-11).
  - `use_tile_swizzle()` (`ac_surface.c:1494`) ya excluye `SHAREABLE`, y los modos sin X no tienen tile swizzle.
  - Son unas 20 líneas en `radv_image.c` más los dos bits en `radv_um.h`.
  - Ojo: vkd3d y la caché de pipelines no cambian, pero sí cambia el `radv-build-id`.
- **(b) Sin parche, por `VK_EXT_image_drm_format_modifier`:** GFX11 publica el modificador `TILE_VER_GFX11 | TILE_GFX9_64K_D` (`ac_surface.c:930-934`). Pero **RADV no ofrece modificadores para formatos comprimidos** (`radv_formats.c:704`, `:761`: `vk_format_is_compressed` → no lista ninguno) y `ac_surface` hace `assert(!compressed)` con modificador (`:3252`). **No sirve para BC.** Sí sirve para la sonda de §4 (E2) con formatos no comprimidos del mismo tamaño de elemento.

**VIctory:**
- Portar `tex_in_place.rs`, `victory-formats/in_place.rs`, `um::heap_at` y los ganchos de `descriptor/host.rs` (`in_place_srv`, `in_place`, `give_up`). Unas 1.000 líneas de su commit son de esto; el resto son diagnósticos aparte.
- Cambiar `Gfx12Mode` por un modo según `gfx_level`.
- Que la pasada `heap_textures`, `Staging::refresh` y las miradas **no toquen** los slots en su lugar (es lo que mide `IN_PLACE_COPIED == 0`).

**Puntos a resolver [I]:**
1. **`LAZY_HIDDEN`:** las páginas de una textura en su lugar tienen que estar visibles para la tarjeta. Habría que hacer `lazy::want` al crear la textura o al ligarla, y en cada re-mapeo. Eso recorta el ahorro de `LAZY_HIDDEN` justo en las páginas de textura. Lloyd usa `cpu_ask` y, si no están, "`Later`".
2. **Ancho de banda:** el espejo es memoria del sistema (heap custom en RAM, `inplace.rs`), y el muestreo BC desde RAM pasa por PCIe. La residencia (`VICTORY_PAGES`, `window_on_card`) sube las páginas calientes a VRAM, pero eso agrega movimientos. #14 ya mostró que la GPU lee memoria del título desde RAM. Hay que medir el tiempo de GPU con y sin.
3. **Páginas sin mapear de un recurso con tiles** (mips no residentes): qué lee la tarjeta en una página del espejo que el título no tiene mapeada (¿cero, como el PRT de la consola, o un fallo de VM?). No lo encontré resuelto en `mesa.patch` ni en `um.rs`. Los shaders traducidos ya leen el espejo por dirección, lo que sugiere que no falla, pero hay que confirmarlo. Si falla, se pierde el dispositivo.
4. **Copias de GPU sobre texturas del título** (bakes, `PLACED_COPIED`): excluirlas, como Lloyd.
5. **La imagen debe caber dentro de un solo `CHUNK`** del espejo (lo controla `heap_at`).

## 4. Experimentos mínimos antes de construir

**E0. Reparto de bytes por modo (sin tarjeta; contador barato o lectura de logs).**
- Sumar `remap_mb` y `first_mb` por `(swizzle, element_bytes, dimensión, slices)`: el histograma de `STRUCTURAL.md` §2.5.1, en `refresh_timed`, en la pasada o en `copy_page_mappings`.
- **Criterio:** si el modo 10 (más el 6) con BC es **≥ 50 %** de los 30,5 MB/frame re-mapeados, seguir con E2/E3. Si domina el 5, priorizar el plan B (§2.4) o el detile en GPU.

**E1. Comparación estática (hecha).**
- `inplace-patterns.py` y su salida: patrones de bit idénticos para `64KB_D` y `4KB_D` con 8 y 16 B, y sin equivalente para `4KB_S`.
- Lógica de mips idéntica.
- Esto es evidencia del modelo de addrlib, no del hardware.

**E2. Sonda en la placa sin parchar Mesa (Linux nativo, fuera del juego, unas 200 líneas, sin Wine).**
1. `vkCreateImage` 2D, formato `R32G32_UINT` (8 B, como BC1) y `R32G32B32A32_UINT` (16 B, como BC7), `extent = (W/4, H/4)`, cadena de mips completa, `TILING_DRM_FORMAT_MODIFIER_EXT` con `VkImageDrmFormatModifierExplicitCreateInfoEXT { modifier = AMD_FMT_MOD | TILE_VERSION=AMD_FMT_MOD_TILE_VER_GFX11(4) | TILE=AMD_FMT_MOD_TILE_GFX9_64K_D(10) }` (`include/drm-uapi/drm_fourcc.h:1682,1714`). El modo 6 no tiene modificador en GFX11 (solo `4K_D_X`), así que con esta sonda solo se prueba 64K.
2. Ligar la imagen y un `VkBuffer` **a la misma `VkDeviceMemory`, offset 0** (alias). Subir con `vkCmdCopyBuffer` los bytes que arma `victory-formats` con `Layout::tile` para una textura BC1 o BC7 `SW_64KB_D` de W×H. Cada bloque lleva su id de (mip, bx, by).
3. `vkCmdCopyImageToBuffer` de cada mip a un buffer lineal y comparar con lo esperado. Tamaños: 1024², 2048×512, 300×200 (no potencia de 2, con cola de mips).
4. Comparar también `vkGetImageMemoryRequirements.size` con `Texture.size` de VIctory.
- Solo vale para los niveles comunes. Los dos últimos mips BC (2×2 y 1×1 texel) no existen en la imagen sin comprimir, pero viven en la cola: su lugar ahí lo cubre E3.
- Con todo igual: el hardware y RADV de esta placa direccionan `64KB_D` como la consola.

**E3. Sonda BC real y muestreo (con el parche de §3.3 a; RADV aparte, con `VK_DRIVER_FILES` como en `radv-um-stats`).**
- Como el `gfx12_probe.rs` de Lloyd, pero en GFX11: imagen BC1 y BC7 con el flag de forzado, ligada a memoria con los bytes de la consola.
- Un compute hace `texelFetch` del texel (1,1) de cada bloque de cada mip y escribe el color. Cada bloque BC1 se codifica con `color0 == color1 == id` en RGB565, así se decodifica a un id.
- Comparar todos los bloques y mips. Prueba el camino real de muestreo (TA) y la cola de mips BC.

**E4. En el juego (después).**
- `VICTORY_TEX_IN_PLACE=1` portado: contadores `made`, `refused` y `later`, `IN_PLACE_COPIED == 0`, `remap_mb` atendido en su lugar, tiempo de GPU (`drm-engine-gfx`) contra la línea base, y capturas.
- **Riesgo principal a vigilar:** pérdida del dispositivo por páginas sin mapear (punto 3 de §3.3).

## 5. Resumen
- **Modo 10 (`SW_64KB_D`) con BC:** el layout de la consola GFX10.3 y el de GFX11 coinciden byte a byte según addrlib, sin depender de los pipes. Mesa ya sabe forzar el modo en GFX11. Falta un parche chico de RADV y portar el código de Lloyd cambiando `ADDR3_*` por `ADDR_SW_64KB_D`. **Viable**, a confirmar con E2/E3.
- **Modo 5 (`SW_4KB_S`):** **no viable en su lugar en RDNA3**, porque GFX11 no tiene `_S` 2D. El plan B es una permutación dentro de 256 B en GPU, que es una copia pero sin trabajo de CPU.
- **La ganancia real depende de E0:** qué parte de los ~34 MB/frame es modo 10 y qué parte es modo 5. Lloyd observó que en este título predominan las `_S`.
