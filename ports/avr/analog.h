/* Dedicated Arduino Nano profile resources: ADC0 and timer 2 channel B. */
#if defined(__AVR_ATmega328P__)
#define PWM_DDR DDRD
#define PWM_PORT PORTD
#define PWM_BIT PD3
#define PWM_NUMBER 3
#define ADC_DDR DDRC
#define ADC_PORT PORTC
#define ADC_BIT PC0
#define ADC_NUMBER 14
#elif defined(__AVR_ATmega2560__)
#define PWM_DDR DDRH
#define PWM_PORT PORTH
#define PWM_BIT PH6
#define PWM_NUMBER 9
#define ADC_DDR DDRF
#define ADC_PORT PORTF
#define ADC_BIT PF0
#define ADC_NUMBER 54
#endif

static uint8_t pwm_level;
static uint8_t pwm_active;

static void set_pwm(uint8_t level) {
    PWM_DDR |= _BV(PWM_BIT);
    TCCR2A = _BV(WGM21) | _BV(WGM20);
    TCCR2B = _BV(CS22);
    if (level && level != 255) {
        OCR2B = level;
        TCCR2A |= _BV(COM2B1);
    } else if (level) {
        PWM_PORT |= _BV(PWM_BIT);
    } else {
        PWM_PORT &= (uint8_t)~_BV(PWM_BIT);
    }
    pwm_active = 1;
    pwm_level = level;
}

static uint16_t analog_command(uint8_t op, uint8_t *data, uint16_t length) {
    if (op == 15 && !length) {
        data[0] = 0;
        data[1] = PWM_NUMBER;
        put16(data + 2, 977);
        data[4] = pwm_level;
        data[5] = pwm_active;
        return 6;
    }
    if (op == 16 && length == 1) {
        set_pwm(data[0]);
        return analog_command(15, data, 0);
    }
    if (op == 17 && !length) {
        data[0] = 0;
        data[1] = ADC_NUMBER;
        data[2] = 10;
        data[3] = 1; /* AVCC */
        return 4;
    }
    if (op == 18 && !length) {
        ADC_DDR &= (uint8_t)~_BV(ADC_BIT);
        ADC_PORT &= (uint8_t)~_BV(ADC_BIT);
        ADMUX = _BV(REFS0); /* AVCC, channel 0 */
        ADCSRB = 0;
        ADCSRA = _BV(ADEN) | _BV(ADSC) | _BV(ADPS2) | _BV(ADPS1) | _BV(ADPS0);
        uint16_t remaining = 25500;
        while ((ADCSRA & _BV(ADSC)) && remaining) --remaining;
        if (!remaining) {
            data[0] = 17;
            return 1;
        }
        data[0] = 0;
        put16(data + 1, ADC);
        return 3;
    }
    data[0] = 3;
    return 1;
}
