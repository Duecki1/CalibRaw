/* -*- C++ -*-
 * Replaces LibRaw's src/decoders/nikonhe.cpp in CalibRaw builds made without
 * CALIBRAW_LIBRAW_NIKON_HE=on, which includes every official build.
 *
 * Nikon HE/HE* RAWs store the sensor data as intoPIX TicoRAW (JPEG XS), a
 * patent-licensed codec. This file keeps every symbol LibRaw's headers declare
 * for the decoder but contains none of it: LibRaw still identifies the files
 * (camera, metadata, embedded previews) and reports their sensor data as
 * unsupported, LIBRAW_FILE_UNSUPPORTED from libraw_unpack, while its decoder
 * name stays nikon_he_load_raw() so CalibRaw can say why.
 *
 * Licensed like the LibRaw file it replaces: LGPL 2.1 or CDDL 1.0, at your
 * choice.
 *
 * It is copied over src/decoders/nikonhe.cpp, or compiled with that directory
 * on the include path, so the relative include below resolves the same way
 * as in the file it replaces.
 */

#include "../../internal/libraw_cxx_defs.h"

int LibRaw::nikonhe_decode_loop1_body(int, int, int, const void *, void *) { return 1; }
int LibRaw::nikonhe_decode_loop1(int, int, const void *, void *) { return 1; }
int LibRaw::nikonhe_decode_loop2_body(int, int, int, void *) { return 1; }
int LibRaw::nikonhe_decode_loop2(int, int, void *) { return 1; }
int LibRaw::nikonhe_decode_loop3_body(int, int, int, void *) { return 1; }
int LibRaw::nikonhe_decode_loop3(int, int, void *) { return 1; }
int LibRaw::nikonhe_decode_loop(void *) { return 1; }

void LibRaw::nikon_he_load_raw() { throw LIBRAW_EXCEPTION_UNSUPPORTED_FORMAT; }
