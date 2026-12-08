/* Included by the Nano adapter after its bounded serialization helpers. */
#include <avr/eeprom.h>

typedef struct {
    volatile uint8_t *direction;
    volatile uint8_t *port;
    volatile uint8_t *input;
    uint8_t mask;
    uint8_t number;
} Pin;

#if defined(__AVR_ATmega328P__)
static const Pin pins[] = {
    {&DDRD, &PORTD, &PIND, _BV(PD7), 7},
    {&DDRB, &PORTB, &PINB, _BV(PB5), 13},
};
#elif defined(__AVR_ATmega2560__)
static const Pin pins[] = {
    {&DDRH, &PORTH, &PINH, _BV(PH4), 7},
    {&DDRB, &PORTB, &PINB, _BV(PB7), 13},
};
#endif

static uint8_t EEMEM gpio_banks[2][16];
static uint8_t gpio_config[2][3];
static uint32_t gpio_generation;
static uint8_t gpio_bank;

static uint8_t gpio_valid(const uint8_t *config) {
    uint8_t mode = config[0], initial = config[1], pull = config[2];
    return mode <= 2 && initial <= 1 && pull <= 1
        && (mode == 2 || !initial) && (mode == 1 || !pull);
}

static void gpio_level(const Pin *pin, uint8_t high) {
    if (high) *pin->port |= pin->mask;
    else *pin->port &= (uint8_t)~pin->mask;
}

static void gpio_apply(uint8_t index) {
    const Pin *pin = &pins[index];
    const uint8_t *config = gpio_config[index];
    *pin->direction &= (uint8_t)~pin->mask;
    gpio_level(pin, config[1] || config[2]);
    if (config[0] == 2) *pin->direction |= pin->mask;
}

static void gpio_init(void) {
    uint8_t record[16];
    for (uint8_t bank = 0; bank < 2; ++bank) {
        eeprom_read_block(record, gpio_banks[bank], sizeof(record));
        uint32_t generation = le32(record);
        if (generation <= gpio_generation || crc_ram(record, 12) != le32(record + 12)
            || !gpio_valid(record + 4) || !gpio_valid(record + 7)) continue;
        memcpy(gpio_config, record + 4, sizeof(gpio_config));
        gpio_generation = generation;
        gpio_bank = bank;
    }
    gpio_apply(0);
    gpio_apply(1);
}

static uint16_t gpio_response(uint8_t *data) {
    data[0] = 0;
    data[1] = 2;
    for (uint8_t index = 0; index < 2; ++index) {
        const Pin *pin = &pins[index];
        const uint8_t *config = gpio_config[index];
        uint8_t *record = data + 2u + 5u * index;
        record[0] = pin->number;
        memcpy(record + 1, config, 3);
        record[4] = !!((config[0] == 2 ? *pin->port : *pin->input) & pin->mask);
        if (!config[0]) record[4] = 0;
    }
    return 12;
}

static uint16_t gpio_command(uint8_t op, uint8_t *data, uint16_t length) {
    if (op == 6 && !length) return gpio_response(data);
    if (op == 6 || (op == 7 && length != 4) || (op == 8 && length != 2)) {
        data[0] = 3;
        return 1;
    }
    uint8_t pin = data[0] == pins[0].number ? 0 : data[0] == pins[1].number ? 1 : 2;
    if (pin == 2 || (op == 8 && (gpio_config[pin][0] != 2 || data[1] > 1))) {
        data[0] = 10;
        return 1;
    }
    if (op == 8) {
        gpio_level(&pins[pin], data[1]);
        return gpio_response(data);
    }
    if (!gpio_valid(data + 1)) {
        data[0] = 3;
        return 1;
    }
    if (!memcmp(gpio_config[pin], data + 1, 3)) {
        gpio_apply(pin);
        return gpio_response(data);
    }
    if (gpio_generation == UINT32_MAX) {
        data[0] = 9;
        return 1;
    }
    uint8_t record[16] = {0};
    uint8_t next = 1u - gpio_bank;
    put32(record, gpio_generation + 1);
    memcpy(record + 4, gpio_config, sizeof(gpio_config));
    memcpy(record + 4 + 3u * pin, data + 1, 3);
    put32(record + 12, crc_ram(record, 12));
    for (uint8_t index = 0; index < sizeof(record); ++index) {
        eeprom_update_byte(&gpio_banks[next][index], record[index]);
    }
    for (uint8_t index = 0; index < sizeof(record); ++index) {
        if (eeprom_read_byte(&gpio_banks[next][index]) != record[index]) {
            data[0] = 6;
            return 1;
        }
    }
    memcpy(gpio_config, record + 4, sizeof(gpio_config));
    gpio_bank = next;
    ++gpio_generation;
    gpio_apply(pin);
    return gpio_response(data);
}
