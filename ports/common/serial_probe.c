#include "serial_probe.h"

enum {
    FLAG = 0x7e, ESC = 0x7d, QUOTE = 0x20,
    IDLE = 0, RECEIVING = 1, ESCAPED = 2,
    MAX_INSTALL = 2164
};

static uint32_t crc_byte(uint32_t crc, uint8_t byte)
{
    crc ^= byte;
    for (unsigned bit = 0; bit < 8; ++bit) {
        const uint32_t mask = (uint32_t)0 - (crc & 1u);
        crc = (crc >> 1) ^ (0xedb88320u & mask);
    }
    return crc;
}

static uint16_t payload_length(const struct ProbeDecoder *decoder)
{
    return (uint16_t)(decoder->header[4] | ((uint16_t)decoder->header[5] << 8));
}

static uint8_t *escape(uint8_t *out, uint8_t byte)
{
    if (byte == ESC || byte == FLAG) {
        *out++ = ESC;
        byte ^= QUOTE;
    }
    *out++ = byte;
    return out;
}

static size_t respond(const struct ProbeDecoder *decoder, uint8_t architecture,
                      const uint8_t *payload, size_t capacity, ProbeHandler handler,
                      uint8_t *wire)
{
    if (decoder->length < PROBE_FRAME_HEADER + 4 ||
        decoder->length != PROBE_FRAME_HEADER + payload_length(decoder) + 4 ||
        (decoder->header[1] & 0x80) != 0 ||
        ~decoder->crc != decoder->received_crc) {
        return 0;
    }
    const uint8_t op = decoder->header[1];
    uint8_t response[PROBE_MAX_RESPONSE];
    size_t body = 0;
    uint8_t status = 3;
    const uint16_t size = payload_length(decoder);
    if (decoder->header[0] != 1) {
        status = 1;
    } else if (op == 1 && size == 0) {
        status = 0;
        body = PROBE_INFO_RESPONSE - 1;
        // Diagnostic build: no app ABI, storage, or hardware claims.
        response[1] = architecture;
        for (size_t i = 2; i <= body; ++i) response[i] = 0;
    } else if (handler && size <= capacity && op != 1) {
        status = handler(op, payload, size, response + 1, &body);
        if (body >= PROBE_MAX_RESPONSE) status = 3;
    }
    response[0] = status;
    const uint8_t count = status ? 1 : (uint8_t)(body + 1);
    const uint8_t header[PROBE_FRAME_HEADER] = {
        1, (uint8_t)(op | 0x80), decoder->header[2], decoder->header[3], count, 0
    };
    uint8_t *out = wire;
    uint32_t crc = UINT32_MAX;
    *out++ = FLAG;
    for (size_t i = 0; i < sizeof(header); ++i) {
        crc = crc_byte(crc, header[i]);
        out = escape(out, header[i]);
    }
    for (size_t i = 0; i < count; ++i) {
        const uint8_t byte = response[i];
        crc = crc_byte(crc, byte);
        out = escape(out, byte);
    }
    for (unsigned shift = 0; shift < 32; shift += 8) {
        out = escape(out, (uint8_t)(~crc >> shift));
    }
    *out++ = FLAG;
    return (size_t)(out - wire);
}

static size_t feed(struct ProbeDecoder *decoder, uint8_t architecture, uint8_t byte,
                   uint8_t *payload, size_t capacity, ProbeHandler handler, uint8_t *wire)
{
    if (byte == FLAG) {
        const size_t count = decoder->state == RECEIVING ? respond(decoder, architecture, payload, capacity, handler, wire) : 0;
        decoder->length = 0;
        decoder->crc = UINT32_MAX;
        decoder->received_crc = 0;
        decoder->state = RECEIVING;
        return count;
    }
    if (decoder->state != RECEIVING && decoder->state != ESCAPED) {
        return 0;
    }
    if (decoder->state == ESCAPED) {
        byte ^= QUOTE;
        if (byte != FLAG && byte != ESC) {
            decoder->state = IDLE;
            return 0;
        }
        decoder->state = RECEIVING;
    } else if (byte == ESC) {
        decoder->state = ESCAPED;
        return 0;
    }
    if (decoder->length < PROBE_FRAME_HEADER) {
        decoder->header[decoder->length] = byte;
        decoder->crc = crc_byte(decoder->crc, byte);
    } else {
        const uint16_t size = payload_length(decoder);
        const uint16_t offset = (uint16_t)(decoder->length - PROBE_FRAME_HEADER);
        if (size > MAX_INSTALL || offset >= size + 4) {
            decoder->state = IDLE;
            return 0;
        }
        if (offset < size) {
            if (offset < capacity) payload[offset] = byte;
            decoder->crc = crc_byte(decoder->crc, byte);
        } else {
            decoder->received_crc |= (uint32_t)byte << (8 * (offset - size));
        }
    }
    ++decoder->length;
    return 0;
}


size_t nrios_probe_feed(struct ProbeDecoder *decoder, uint8_t architecture, uint8_t byte,
                       uint8_t wire[static PROBE_WIRE])
{
    return feed(decoder, architecture, byte, NULL, 0, NULL, wire);
}

size_t nrios_trial_feed(struct ProbeDecoder *decoder, uint8_t architecture, uint8_t byte,
                       uint8_t *payload, size_t capacity, ProbeHandler handler,
                       uint8_t wire[static PROBE_TRIAL_WIRE])
{
    return feed(decoder, architecture, byte, payload, capacity, handler, wire);
}
