/* AVR hardware TWI on the Arduino Nano and Mega header. */
#include <util/twi.h>

#if defined(__AVR_ATmega328P__)
#define TWI_DDR DDRC
#define TWI_PORT PORTC
#define TWI_PINS (_BV(PC4) | _BV(PC5))
#define TWI_SDA_NUMBER 18
#define TWI_SCL_NUMBER 19
#define TWI_POWER PRR
#elif defined(__AVR_ATmega2560__)
#define TWI_DDR DDRD
#define TWI_PORT PORTD
#define TWI_PINS (_BV(PD1) | _BV(PD0))
#define TWI_SDA_NUMBER 20
#define TWI_SCL_NUMBER 21
#define TWI_POWER PRR0
#endif

#define TWI_MAX_BYTES 16u
#define TWI_POLL_BUDGET 20000u
#define TWI_STOP_BUDGET 3000u
#define TWI_LOST_BUS UINT8_MAX

static uint8_t twi_step(uint8_t action, uint8_t expected, uint16_t *polls) {
    TWCR = _BV(TWINT) | _BV(TWEN) | action;
    while (!(TWCR & _BV(TWINT))) {
        if (!--*polls) return 17;
    }
    uint8_t state = TW_STATUS;
    if (state == expected) return 0;
    if (state == TW_MT_ARB_LOST) return TWI_LOST_BUS;
    if (state == TW_MT_SLA_NACK || state == TW_MT_DATA_NACK || state == TW_MR_SLA_NACK) return 16;
    return 15;
}

static uint8_t twi_address(uint8_t address, uint8_t read, uint8_t repeated, uint16_t *polls) {
    uint8_t status = twi_step(_BV(TWSTA), repeated ? TW_REP_START : TW_START, polls);
    if (status) return status;
    TWDR = (uint8_t)((address << 1) | read);
    return twi_step(0, read ? TW_MR_SLA_ACK : TW_MT_SLA_ACK, polls);
}

static uint8_t twi_transfer(uint8_t address, const uint8_t *write, uint8_t write_len,
                            uint8_t *read, uint8_t read_len) {
    const uint8_t previous_control = TWCR & (_BV(TWEA) | _BV(TWIE));
    if ((TWCR & _BV(TWEN)) || (TWI_POWER & _BV(PRTWI)) || (TWI_DDR & TWI_PINS)) return 15;
    const uint8_t previous_bitrate = TWBR;
    const uint8_t previous_prescaler = TWSR & (_BV(TWPS0) | _BV(TWPS1));
    const uint8_t previous_pulls = TWI_PORT & TWI_PINS;
    TWI_PORT &= (uint8_t)~TWI_PINS; // Use external pull-ups appropriate to the module.
    TWSR = 0;
    TWBR = 72; // SCL = 16 MHz / (16 + 2 * 72), prescaler 1.

    uint16_t polls = TWI_POLL_BUDGET;
    uint8_t status = 0;
    if (write_len) {
        status = twi_address(address, 0, 0, &polls);
        for (uint8_t i = 0; !status && i < write_len; ++i) {
            TWDR = write[i];
            status = twi_step(0, TW_MT_DATA_ACK, &polls);
        }
    }
    if (!status && read_len) {
        status = twi_address(address, 1, write_len != 0, &polls);
        for (uint8_t i = 0; !status && i < read_len; ++i) {
            const uint8_t ack = i + 1 < read_len;
            status = twi_step(ack ? _BV(TWEA) : 0, ack ? TW_MR_DATA_ACK : TW_MR_DATA_NACK, &polls);
            if (!status) read[i] = TWDR;
        }
    }

    if (status == TWI_LOST_BUS) {
        status = 15; // A different controller owns the bus; do not generate STOP.
    } else {
        TWCR = _BV(TWINT) | _BV(TWEN) | _BV(TWSTO);
        uint16_t remaining = TWI_STOP_BUDGET;
        while ((TWCR & _BV(TWSTO)) && --remaining) {}
        if (!remaining) status = 17;
    }
    TWCR = previous_control; // Disable TWI, even if the external lines stay low.
    TWBR = previous_bitrate;
    TWSR = previous_prescaler;
    TWI_PORT |= previous_pulls;
    return status;
}

static uint16_t twi_command(uint8_t op, uint8_t *data, uint16_t length) {
    if (op == 13 && !length) {
        data[0] = 0;
        data[1] = TWI_SDA_NUMBER;
        data[2] = TWI_SCL_NUMBER;
        data[3] = TWI_MAX_BYTES;
        data[4] = TWI_MAX_BYTES;
        data[5] = 0; // The firmware releases its controller lease before replying.
        return 6;
    }
    if (op != 14 || length < 3 || data[0] < 0x08 || data[0] > 0x77
        || data[1] > TWI_MAX_BYTES || data[2] > TWI_MAX_BYTES
        || (!data[1] && !data[2]) || length != 3u + data[1]) {
        data[0] = 3;
        return 1;
    }
    const uint8_t read_len = data[2];
    data[0] = twi_transfer(data[0], data + 3, data[1], data + 1, read_len);
    return data[0] ? 1 : 1u + read_len;
}
