/* AVR SPI controller on the usual Arduino Nano and Mega header pins. */
#if defined(__AVR_ATmega328P__)
#define SPI_SCK PB5
#define SPI_MOSI PB3
#define SPI_MISO PB4
#define SPI_CS PB2
#define SPI_SCK_NUMBER 13
#define SPI_MOSI_NUMBER 11
#define SPI_MISO_NUMBER 12
#define SPI_CS_NUMBER 10
#define SPI_POWER PRR
#elif defined(__AVR_ATmega2560__)
#define SPI_SCK PB1
#define SPI_MOSI PB2
#define SPI_MISO PB3
#define SPI_CS PB0
#define SPI_SCK_NUMBER 52
#define SPI_MOSI_NUMBER 51
#define SPI_MISO_NUMBER 50
#define SPI_CS_NUMBER 53
#define SPI_POWER PRR0
#endif

#define SPI_OUTPUTS (_BV(SPI_SCK) | _BV(SPI_MOSI) | _BV(SPI_CS))
#define SPI_PINS (SPI_OUTPUTS | _BV(SPI_MISO))
#define SPI_MAX_BYTES 32u
#define SPI_POLL_BUDGET 20000u

static uint16_t spi_command(uint8_t op, uint8_t *data, uint16_t length) {
    if (op == 21 && !length) {
        data[0] = 0;
        data[1] = SPI_SCK_NUMBER;
        data[2] = SPI_MOSI_NUMBER;
        data[3] = SPI_MISO_NUMBER;
        data[4] = SPI_CS_NUMBER;
        data[5] = SPI_MAX_BYTES;
        put32(data + 6, 1000000UL);
        return 10;
    }
    if (op != 22 || length < 2 || length > 1u + SPI_MAX_BYTES || data[0] > 3) {
        data[0] = 3;
        return 1;
    }

#if defined(__AVR_ATmega328P__)
    /* D13 is the existing Nano GPIO slot as well as the hardware SCK pin. */
    if (gpio_config[1][0]) {
        data[0] = 25;
        return 1;
    }
#endif
    const uint8_t prior_control = SPCR;
    if ((prior_control & _BV(SPE)) || (SPI_POWER & _BV(PRSPI)) || (DDRB & SPI_PINS)) {
        data[0] = 25;
        return 1;
    }
    const uint8_t prior_pull = PORTB & SPI_PINS;
    const uint8_t prior_speed = SPSR & _BV(SPI2X);
    const uint8_t mode = data[0];
    const uint8_t idle_clock = mode & 2 ? _BV(SPI_SCK) : 0;
    uint8_t status = 0;
    uint16_t polls = SPI_POLL_BUDGET;

    /* Set CS high and establish SCK's idle level before enabling outputs. */
    PORTB = (PORTB & (uint8_t)~SPI_PINS) | _BV(SPI_CS) | idle_clock;
    DDRB |= SPI_OUTPUTS;
    SPSR = 0;
    SPCR = _BV(SPE) | _BV(MSTR) | _BV(SPR0)
        | (mode & 2 ? _BV(CPOL) : 0) | (mode & 1 ? _BV(CPHA) : 0);
    (void)SPSR;
    (void)SPDR;
    PORTB &= (uint8_t)~_BV(SPI_CS);

    for (uint8_t index = 1; index < length; ++index) {
        SPDR = data[index];
        uint8_t flags;
        do {
            flags = SPSR;
            if (!(flags & (_BV(SPIF) | _BV(WCOL))) && !--polls) {
                status = 20;
                break;
            }
        } while (!(flags & (_BV(SPIF) | _BV(WCOL))));
        if (status) break;
        data[index] = SPDR;
        if ((flags & _BV(WCOL)) || !(SPCR & _BV(MSTR))) {
            status = 26;
            break;
        }
    }

    /* Release the external device even after a timeout. Return the leased
     * pins to inputs and restore their original pulls and disabled SPI state. */
    PORTB |= _BV(SPI_CS);
    SPCR = prior_control;
    (void)SPSR;
    (void)SPDR;
    SPSR = prior_speed;
    DDRB &= (uint8_t)~SPI_OUTPUTS;
    PORTB = (PORTB & (uint8_t)~SPI_PINS) | prior_pull;
    data[0] = status;
    return status ? 1 : length;
}
