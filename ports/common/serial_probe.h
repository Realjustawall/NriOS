#ifndef NRIOS_SERIAL_PROBE_H
#define NRIOS_SERIAL_PROBE_H

#include <stddef.h>
#include <stdint.h>

enum {
    PROBE_FRAME_HEADER = 6,
    PROBE_INFO_RESPONSE = 22,
    PROBE_WIRE = 2 + 2 * (PROBE_FRAME_HEADER + PROBE_INFO_RESPONSE + 4),
    PROBE_MAX_RESPONSE = 65,
    PROBE_TRIAL_WIRE = 2 + 2 * (PROBE_FRAME_HEADER + PROBE_MAX_RESPONSE + 4)
};

struct ProbeDecoder {
    uint32_t crc;
    uint32_t received_crc;
    uint16_t length;
    uint8_t header[PROBE_FRAME_HEADER];
    uint8_t state;
};

/* Zero-initialize once; each byte yields zero or one complete encoded reply. */
size_t nrios_probe_feed(struct ProbeDecoder *decoder, uint8_t architecture, uint8_t byte,
                     uint8_t wire[static PROBE_WIRE]);

// The handler receives a complete, CRC-checked request payload. It writes
// result bytes after the status byte, and returns that status separately.
typedef uint8_t (*ProbeHandler)(uint8_t op, const uint8_t *, size_t, uint8_t *, size_t *);
size_t nrios_trial_feed(struct ProbeDecoder *decoder, uint8_t architecture, uint8_t byte,
                       uint8_t *payload, size_t capacity, ProbeHandler handler,
                       uint8_t wire[static PROBE_TRIAL_WIRE]);

#endif
