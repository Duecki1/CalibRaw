# Historial persistente por foto en CalibRaw

Plan original para CalibRaw 1.6.1, revisado sobre `659b0d27`. El formato y el comportamiento implementados se describen en [ARCHITECTURE.md](ARCHITECTURE.md).

**Alcance implementado.** Guardado automático por foto y copia virtual, cursor con Deshacer y Rehacer, protección al volver rápidamente a la foto, cierre diferido en escritorio y limpieza desde el menú contextual de un paso. El trabajador que abre la foto prepara ambos lados completos antes de mostrarla. La lectura por demanda y los controles opcionales de configuración quedan como propuestas. Cambiar de perfil de cámara sigue iniciando un historial.

**Compatibilidad.** El primer fork guardaba el historial en el esquema 19. El proyecto original asignó los esquemas 19 a 22 a nuevos ajustes. Al abrir un archivo 19 con historial, CalibRaw recupera la edición activa y los pasos de ambos lados antes de guardarlo en el esquema 23. Si la recuperación es parcial, se omite la reescritura automática. Los archivos sin historial siguen usando la versión mínima que requieren sus ajustes. Para abrir un archivo con historial actualizado se necesita un lector compatible con el esquema 23.

## Resultado esperado

En la foto A, ajusto la exposición, recorto y pinto una máscara. Deshago la máscara, edito la foto B y cierro CalibRaw. Al volver a A, veo el recorte seleccionado. **Deshacer** vuelve a la exposición y **Rehacer** permite volver al recorte y recuperar la máscara. La foto B conserva su propia secuencia. Todo sucede sin guardar instantáneas a mano.

El alcance es el historial del panel de revelado de cada foto y copia virtual. Quedan fuera la navegación, el zoom, las previsualizaciones al pasar el puntero, los borradores de herramientas y un historial global de operaciones de archivos. Los pasos descartados antes de instalar esta función no se pueden reconstruir a partir de la edición final.

## Qué tomar de otros editores

| Producto | Comportamiento documentado | Aplicación a CalibRaw |
| --- | --- | --- |
| Lightroom Classic | El catálogo conserva los cambios. El panel ordena los ajustes por foto. Si se vuelve atrás y se edita, se sustituyen los pasos posteriores. Se pueden guardar instantáneas y limpiar el historial conservando el aspecto. [Catálogo](https://helpx.adobe.com/lightroom-classic/desktop/technical-support/workflow-issues/catalog-issues/catalog-faq-lightroom.html) y [panel Historial](https://helpx.adobe.com/lightroom-classic/desktop/process-and-develop-photos/develop-module-options.html). | Mantener la lista, la posición activa y los pasos disponibles para rehacer. Conservar las instantáneas con nombre por separado. |
| Lightroom de escritorio | Ofrece versiones automáticas por sesión y versiones con nombre. [Versiones](https://helpx.adobe.com/lightroom/desktop/edit-photos/edit-photos.html). | Una versión por sesión sería insuficiente para deshacer cada ajuste. Se podría agrupar la lista por sesión más adelante. |
| Capture One | Las variantes comparten el original y conservan ajustes propios. Los catálogos y las sesiones guardan los ajustes de distintas formas. Su ayuda indica que carece de un panel dedicado al historial. [Variantes](https://support.captureone.com/hc/en-us/articles/360002534838-Creating-copies-of-variants), [almacenamiento](https://support.captureone.com/hc/en-us/articles/27502751010333-How-Catalog-and-Session-backups-work-in-Capture-One) e [historial](https://support.captureone.com/hc/en-us/articles/360017081157-Is-there-a-history-of-editing-steps). | Aislar cada copia virtual. La documentación consultada no confirma que la pila de Deshacer sobreviva al cierre. |

## Diagnóstico del código

- [EditHistory](../crates/calibraw-ui/src/app/edit_history.rs) mantiene `undo`, `current` y `redo`. Agrupa interacciones, permite saltar a un estado y vacía `redo` cuando se crea un paso nuevo. Admite 256 pasos anteriores o 128 en dispositivos de memoria limitada.
- [Apertura del documento](../crates/calibraw-ui/src/app/lifecycle/documents.rs) llama a `reset_edit_history` al cambiar de documento y al instalar la foto. El segundo reinicio deja solo la edición cargada.
- [SidecarSaveRequest](../crates/calibraw-ui/src/app/persistence_state.rs) lleva la edición actual y las instantáneas con nombre. Falta la secuencia de pasos. El [autoguardado](../crates/calibraw-ui/src/app/sidecar_persistence.rs) programa el guardado a los 900 ms, espera a que termine la interacción y también guarda al cambiar de foto. Al salir, `flush_sidecar_on_exit` espera como máximo dos segundos.
- [Conversión de instantáneas](../crates/calibraw-ui/src/app/edit_history/snapshots.rs) ya convierte entre `EditSnapshot` y `EditState`. [El formato de instantáneas](../crates/calibraw-core/src/sidecar/snapshots.rs) ya comparte datos voluminosos y permite leer estados individualmente. Sirve de referencia para separar los datos de disco de los de la interfaz.

## Decisión de almacenamiento

Añadir una sección opcional `history` al archivo de ajustes que ya acompaña a cada foto, por ejemplo `A.CR3.calibraw` y `A.CR3.vc1.calibraw`. Usar `SidecarTarget` para identificar la versión, incluido el destino de Android. Así la edición y el historial viajan juntos al mover o respaldar la foto con sus ajustes. El RAW queda intacto.

Esta opción evita mantener un catálogo central y coordinar dos escrituras independientes. Su coste es que cada guardado puede mover más datos y que las versiones antiguas rechazarán un formato nuevo. Antes de activarla por defecto, medir ese coste y ofrecer una salida compatible. Si el coste es excesivo, evaluar un archivo auxiliar por versión con una referencia a la edición guardada. No introducir los dos mecanismos a la vez.

### Contrato propuesto

1. Mantener `edits` como fuente de la imagen actual. Guardar los estados anteriores de más antiguo a más reciente y los posteriores en orden de Rehacer. La posición activa equivale al número de estados anteriores. Al reconstruir la cola interna de Rehacer, invertir el orden una sola vez. No duplicar el estado central.
2. Registrar una versión del formato, la huella de la edición asociada y una revisión de historial que cambie incluso si dos secuencias terminan con el mismo aspecto. Excluir el historial de las huellas de revelado y miniatura. Conservar la huella inicial de la foto.
3. Representar cada estado mediante ajustes recuperables y referencias compartidas a máscaras, profundidad, retoques y otros bloques repetidos. Evitar anidar historiales o instantáneas. Guardar valores y claves estables, nunca traducciones, identificadores de memoria ni texturas. Regenerar identificadores y descripciones con `EditStep::between` cuando estén disponibles los estados vecinos. Identificar el primer estado retenido como base si hubo recorte del historial.
4. Conservar hasta 256 transiciones en disco por versión. En dispositivos limitados, cargar una ventana de hasta 128 transiciones alrededor del cursor y desplazarla al navegar. Retener el resto codificado. Nunca cargar una cola mayor que su límite en `push_bounded`, que actualmente comprueba igualdad. Abrir o puntuar en un dispositivo limitado no debe recortar el historial.
5. Recortar desde los extremos más alejados del cursor, conservando una secuencia continua y dando prioridad a los pasos inmediatos a ambos lados. Informar del recorte. La edición actual y las instantáneas con nombre tienen prioridad. Nunca borrar una instantánea para hacer sitio.
6. Reservar el esquema 23 solo cuando haya historial. Leer archivos anteriores con su edición como base. Permitir desactivar el registro y ofrecer una copia sin historial con el esquema mínimo que requieran los demás ajustes. Desactivar el registro no debe borrar silenciosamente los pasos existentes. Si se sigue editando sin registrar, ofrecer antes conservar una copia o limpiar el historial.

El [límite del archivo](../crates/calibraw-core/src/sidecar.rs) es 128 MiB en Android y 1 GiB en escritorio. Las instantáneas tienen su propio máximo de 64 MiB. Medir el tamaño codificado y limitar también la memoria al decodificar. Para portabilidad, hacer que el historial añadido quepa en el margen hasta 128 MiB. Si la edición y las instantáneas ya lo exceden en escritorio, guardarlas según las reglas actuales y avisar de la omisión del historial.

## Plan de implementación

### 1. Formato y compatibilidad

En `calibraw-core/src/sidecar`, definir los tipos de disco, validación, límites y lectura diferida. Compartir con las instantáneas los conversores y la gestión de recursos que resulten comunes. Validar cada estado con las mismas reglas de migración que una edición. Leer la edición vigente aunque falle un paso aislado de una sección bien formada. Cortar la secuencia de ese lado en el primer paso irrecuperable y avisar. Si todo el archivo es ilegible, mantener la protección actual de copia y recuperación.

Añadir una muestra con el cursor en una posición intermedia en `data/formats/sidecar/`, generar los resultados de referencia con `CALIBRAW_PARITY_BLESS=1` y revisar las diferencias.

**Criterio de salida.** Los archivos antiguos abren igual. Una secuencia guardada y leída conserva el orden, el estado activo y la posibilidad de rehacer. Cambiar solo el historial no cambia la imagen exportada ni marca una imagen sin ajustes como editada.

### 2. Captura y restauración en Revelado

En `edit_history.rs`, extraer una vista inmutable de los estados confirmados para la misma revisión que se entrega al guardado. Compartir los datos pesados. Reutilizar `to_saved` y `from_saved` revisando la selección de máscaras, el perfil de cámara y los indicadores de IA que la conversión actual toma del documento activo. Cuando un resultado de IA completa un paso anterior, actualizar también su representación guardada sin crear un paso ficticio.

Al reconstruir estados contiguos, reutilizar las mismas referencias `Arc` para máscaras y retoques iguales, como hace `ReadSnapshot::read`. [El cálculo de diferencias](../crates/calibraw-ui/src/app/edit_history/step_changes.rs) usa la identidad de esas referencias. Probar que un paso de exposición no aparezca como cambio de máscara tras reabrir. Marcar el historial pendiente de guardado si un resultado tardío modifica solo estados anteriores o posteriores.

En `lifecycle/documents.rs`, mantener la limpieza al salir de una foto. Al instalar la siguiente, restaurar su secuencia solo si coinciden destino, generación, edición y perfil. Hacerlo antes de que una reescritura por migración pueda perder la sección. Si el perfil cambia y obliga a reabrir el RAW, conservar el historial previo como copia recuperable e iniciar una base compatible. Dejar la navegación entre perfiles para otra fase.

Mostrar la edición actual primero. Preparar el historial en segundo plano, con lectura por demanda de recursos pesados. Si se edita durante la carga, conservar los nuevos pasos sobre la misma base y descartar únicamente la rama de Rehacer que quedó invalidada. No permitir que una respuesta tardía sustituya la edición activa. Mantener el panel, sus atajos, la previsualización y la creación de instantáneas desde un paso.

**Criterio de salida.** Abrir, explorar y cerrar sin editar conserva el cursor y Rehacer. Arrastrar un deslizador crea un único paso. Volver atrás y editar elimina solo el futuro de esa foto.

### 3. Guardado, navegación rápida y cierre

- Extender `SidecarSaveRequest` y el proceso de guardado existente. Confirmar la interacción antes de cambiar de foto, guardar manualmente o cerrar. Agrupar solicitudes pendientes conservando la secuencia completa de la última revisión, incluidos los cambios de cursor. Codificar y escribir fuera del hilo de interfaz.
- Distinguir un historial pendiente de lectura de uno vacío. Mientras se carga, cada solicitud debe conservar la sección original codificada y los pasos nuevos. Integrarlos en el trabajador antes de escribir, incluso si la ventana ya está cerrándose.
- En A → B → A, si A todavía se está guardando, entregar juntos los ajustes y el historial pendientes de A o esperar su confirmación en segundo plano antes de leer el disco. Mantener esa revisión recuperable si la escritura falla. Una respuesta antigua nunca debe marcar como guardada una revisión posterior.
- En escritorio, iniciar el cierre antes de `on_exit`. Mientras haya cambios pendientes, mostrar el progreso sin bloquear la ventana. Cerrar tras confirmar los guardados de todos los destinos. Ante error, ofrecer reintentar, cancelar el cierre o salir descartando explícitamente lo pendiente. Mantener el vaciado final como respaldo. En Android, anticipar el guardado al pasar a segundo plano.
- Conservar las garantías de escritura de cada plataforma y ampliar [la detección de conflictos](../crates/calibraw-core/src/sidecar/conflict.rs) para detectar también un historial externo diferente con idéntica edición final. Preservar la copia en conflicto antes de reemplazarla. No mezclar ramas de dos ventanas.

**Criterio de salida.** Cambiar en menos de 900 ms y cerrar con una escritura de más de dos segundos conserva los pasos al completar un cierre normal. Tras una interrupción forzada, el compromiso se limita al último guardado confirmado.

### 4. Biblioteca, privacidad y despliegue

| Operación | Resultado propuesto |
| --- | --- |
| Puntuar, etiquetar, cambiar el nombre o mover | Conservar el historial de cada versión sin añadir pasos de revelado. |
| Crear una copia virtual | Partir del aspecto elegido, mantener las reglas actuales para instantáneas y comenzar una secuencia independiente. |
| Pegar, aplicar un ajuste, importar o restablecer desde Biblioteca | Registrar un paso en cada destino con su estado anterior. Evitar que el restablecimiento elimine un archivo con pasos recuperables. No trasladar el historial de la foto de origen. |
| Limpiar historial | Con confirmación, conservar el aspecto vigente y las instantáneas. Eliminar Deshacer y Rehacer solo de la versión elegida. |
| Compartir un paquete de ajustes | Excluir el historial por defecto. Advertir que compartir directamente el archivo completo puede revelar retoques o contenido previamente oculto. |

Actualizar los flujos de escritorio y Android, traducciones, documentación del formato y tabla de tareas en segundo plano de [ARCHITECTURE.md](ARCHITECTURE.md). Probar primero con archivos de trabajo duplicados. No convertir una biblioteca en masa ni reescribir una foto antigua solo por abrirla para consultar su historial.

## Pruebas antes de habilitarlo

| Escenario | Comprobación |
| --- | --- |
| A → B → A, reinicio y segunda reapertura | Misma lista, cursor, vista y resultado de Deshacer y Rehacer en cada foto. Repetir con dos fotos del mismo nombre en carpetas distintas y una copia virtual. |
| Deshacer hasta el inicio y cerrar | La edición inicial mantiene todos los pasos de Rehacer, aunque la foto se vea sin editar. |
| Escritorio → Android → escritorio | Con 256 pasos que quepan en el archivo, puntuar en Android y comprobar que vuelven los 256 y el cursor original. |
| Abrir con carga lenta, editar y cerrar enseguida | Conservar la secuencia previa y la nueva edición, incluso si la carga del panel no terminó. |
| Máscaras IA, pincel, retoque, LUT, lente y recorte | Comparar estados y renderizados antes y después, con los mismos recursos disponibles. Probar un recurso ausente y un resultado de IA tardío. |
| Guardado lento, disco lleno, permisos denegados o dos ventanas | Ningún éxito falso. Reintento recuperable, original protegido y conflictos preservados. |
| Archivo antiguo, historial dañado, límite de pasos y memoria | La edición válida abre. Se advierte de cualquier pérdida de pasos. Las instantáneas sobreviven. |
| Rendimiento en escritorio y dispositivo limitado | Medir tamaño, memoria máxima, tiempo hasta primera vista, primer Deshacer y cierre con 0, 20, 128 y 256 pasos según el dispositivo. Comparar con el mismo RAW sin historial y revisar los bloqueos de interfaz. |

Ejecutar las comprobaciones de [desarrollo](DEVELOPMENT.md), las pruebas de compatibilidad de formatos y la revisión de interfaz con GPU. Dar prioridad a las regresiones de concurrencia en navegación rápida, guardados solapados y cierre. Registrar las medidas antes de fijar el presupuesto final de almacenamiento.
