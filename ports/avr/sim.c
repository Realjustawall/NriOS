/* Host UART bridge. Flash is persisted as bytes to model a power cycle. */
#define _POSIX_C_SOURCE 200809L
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

#include <simavr/avr_adc.h>
#include <simavr/avr_eeprom.h>
#include <simavr/avr_ioport.h>
#include <simavr/avr_spi.h>
#include <simavr/avr_twi.h>
#include <simavr/avr_uart.h>
#include <simavr/sim_avr.h>
#include <simavr/sim_hex.h>
#include <simavr/sim_io.h>
#include <simavr/sim_irq.h>

static volatile sig_atomic_t stopped;
static int client = -1;
static int paused;

static int run_instruction(avr_t *avr) {
    const int boot_entry = avr->reset_pc && avr->pc == avr->reset_pc;
    int fuse_register = -1;
    uint8_t fuse_data = 0;
    if (!(avr->lockbits & 4u) && avr->pc < avr->flashend) {
        const uint16_t opcode = avr->flash[avr->pc] | (uint16_t)avr->flash[avr->pc + 1] << 8;
        const uint8_t spm_mode = avr->data[0x57] & 7u;
        if (opcode == 0x95e8u && (spm_mode == 3 || spm_mode == 5)) {
            fprintf(stderr, "AVR firmware attempted erase/write while BLB01 was locked\n");
            return cpu_Crashed;
        }
    }
    if ((avr->data[0x57] & 0x3fu) == 0x09u && avr->pc < avr->flashend) {
        // simavr 1.6 implements LPM but does not map AVR fuse/lock space.
        // Model the completed read by writing its destination register.
        const uint16_t opcode = avr->flash[avr->pc] | (uint16_t)avr->flash[avr->pc + 1] << 8;
        const uint16_t z = avr->data[R_ZL] | (uint16_t)avr->data[R_ZH] << 8;
        if (opcode == 0x95c8u) fuse_register = 0;
        else if ((opcode & 0xfe0fu) == 0x9004u) fuse_register = (opcode >> 4) & 31u;
        if (z == 1) fuse_data = avr->lockbits;
        else if (z == 3) fuse_data = avr->fuse[1];
        else fuse_register = -1;
    }
    int state = avr_run(avr);
    if (boot_entry && avr->pc != 0) {
        fprintf(stderr, "AVR boot reset vector did not jump to the application vector table\n");
        return cpu_Crashed;
    }
    if (fuse_register >= 0) {
        avr->data[fuse_register] = fuse_data;
        avr->data[0x57] &= (uint8_t)~0x09u;
    }
    return state;
}

typedef struct {
    uint16_t app_begin;
    uint16_t app_bytes;
    uint16_t kernel_begin;
    uint16_t peak[3]; // Kernel, app slot 1, app slot 2.
    unsigned invalid_samples;
    int waiting_for_spl;
} StackMeter;

static void measure_stack(StackMeter *meter, const avr_t *avr, uint32_t previous_pc) {
    const uint16_t instruction = avr->flash[previous_pc]
        | (uint16_t)avr->flash[previous_pc + 1] << 8;
    if ((instruction & 0xf800u) == 0xb800u) {
        const uint8_t port = ((instruction >> 5) & 0x30u) | (instruction & 0x0fu);
        // GCC and the context-switch assembly update SPH then SPL. Skip
        // the transient mixed address between the two OUT instructions.
        if (port == R_SPH - 32) meter->waiting_for_spl = 1;
        if (port == R_SPL - 32) meter->waiting_for_spl = 0;
    }
    if (meter->waiting_for_spl) return;

    const uint16_t sp = avr->data[R_SPL] | (uint16_t)avr->data[R_SPH] << 8;
    uint16_t top = avr->ramend;
    unsigned stack = 0;
    if (sp >= meter->app_begin && sp < meter->app_begin + 2u * meter->app_bytes) {
        stack = 1u + (sp - meter->app_begin) / meter->app_bytes;
        top = meter->app_begin + stack * meter->app_bytes - 1u;
    } else if (sp < meter->kernel_begin || sp > top) {
        ++meter->invalid_samples;
        return;
    }
    const uint16_t depth = top - sp;
    if (depth > meter->peak[stack]) meter->peak[stack] = depth;
}

typedef struct {
    avr_t *avr;
    avr_irq_t *input;
    uint8_t chip_select;
    uint8_t outputs;
    uint8_t transfer_seen;
} SpiTarget;

static void stop(int unused) {
    (void)unused;
    stopped = 1;
}

static void uart_tx(struct avr_irq_t *irq, uint32_t byte, void *context) {
    (void)irq;
    SpiTarget *target = context;
    if (target->transfer_seen) {
        avr_ioport_state_t port = {0};
        if (avr_ioctl(target->avr, AVR_IOCTL_IOPORT_GETSTATE('B'), &port)
            || (port.ddr & target->outputs) || (target->avr->data[0x4c] & 0x40)) {
            fprintf(stderr, "SPI pin lease was not released before the UART reply\n");
            stopped = 1;
            return;
        }
        target->transfer_seen = 0;
    }
    uint8_t value = (uint8_t)byte;
    if (client >= 0 && send(client, &value, 1, MSG_NOSIGNAL) != 1) stopped = 1;
}

static void xon(struct avr_irq_t *irq, uint32_t value, void *unused) {
    (void)irq; (void)value; (void)unused;
    paused = 0;
}

static void xoff(struct avr_irq_t *irq, uint32_t value, void *unused) {
    (void)irq; (void)value; (void)unused;
    paused = 1;
}


static void spi_tx(struct avr_irq_t *irq, uint32_t value, void *context) {
    (void)irq;
    SpiTarget *target = context;
    avr_ioport_state_t port = {0};
    uint8_t control = target->avr->data[0x4c]; // SPCR on both AVR models.
    if (avr_ioctl(target->avr, AVR_IOCTL_IOPORT_GETSTATE('B'), &port)
        || (port.port & target->chip_select)
        || (port.ddr & target->outputs) != target->outputs
        || (control & 0x53) != 0x51) { // SPE, MSTR and the 16× clock divisor.
        fprintf(stderr, "SPI transfer with invalid select, pin directions, or controller mode\n");
        stopped = 1;
        return;
    }
    target->transfer_seen = 1;
    uint8_t mode = (control >> 2) & 3u;
    if (mode == 0 && value == 0xef) {
        // Suppress the simulated completion flag for the timeout fixture.
        target->avr->data[0x4d] &= (uint8_t)~0x80u; // SPSR.SPIF.
        return;
    }
    if (mode == 0 && value == 0xee) {
        // Inject a write collision after the simulated transfer completes.
        target->avr->data[0x4d] |= 0x40; // SPSR.WCOL.
    }
    avr_raise_irq(target->input, (uint8_t)value ^ 0xa5u ^ mode);
}

typedef struct {
    uint8_t pixels[8][128];
    uint8_t written[8];
    uint8_t page;
    uint8_t on;
} Display;

typedef struct {
    avr_t *avr;
    avr_irq_t *input;
    avr_io_write_t control_write;
    void *control_context;
    uint8_t registers[256];
    uint8_t sensors[2][256];
    avr_cycle_count_t conversion_end[2];
    uint8_t triggered[2];
    Display displays[2];
    avr_cycle_count_t delayed_until;
    uint8_t packet[16];
    uint8_t packet_len;
    uint8_t display_select;
    uint8_t page_select;
    uint8_t display_slow;
    uint8_t display_present;
    uint8_t reg;
    uint8_t address;
    uint8_t select_register;
    uint8_t read_index;
    uint8_t awaiting_address_status;
    uint8_t stalled;
    uint8_t pending;
} TwiTarget;

static int display_packet(Display *screen, const uint8_t *packet, uint8_t length) {
    if (length < 2) return 0;
    if (packet[0] == 0x40) {
        const uint8_t page = screen->page;
        const uint8_t count = length - 1;
        if (screen->on || page >= 8 || screen->written[page] + count > 128) return 0;
        memcpy(screen->pixels[page] + screen->written[page], packet + 1, count);
        screen->written[page] += count;
        return 1;
    }
    if (packet[0] != 0x00) return 0;
    uint8_t command = packet[1];
    if (command == 0xae) {
        if (length != 15 || packet[5] != 0x3f || packet[10] != 0x14
            || packet[11] != 0x20 || packet[12] != 0x02) return 0;
        memset(screen->written, 0, sizeof(screen->written));
        screen->page = UINT8_MAX;
        screen->on = 0;
    } else if (command >= 0xb0 && command <= 0xb7) {
        if (length != 4 || packet[2] != 0 || packet[3] != 0x10) return 0;
        screen->page = command - 0xb0;
    } else if (command == 0xaf) {
        for (unsigned i = 0; i < sizeof(screen->written); ++i) {
            if (screen->written[i] != 128) return 0;
        }
        screen->on = 1;
    } else if (command != 0xda) {
        return 0;
    }
    return 1;
}

/* Fixture-only monitor at address 0x3e. Read the selected GDDRAM page at
 * offsets 0–127, or use the control registers to exercise bus failures. */
static void display_monitor_write(TwiTarget *target, uint8_t reg, uint8_t value) {
    switch (reg) {
    case 0xfc: target->display_select = value & 1u; break;
    case 0xfd: target->page_select = value & 7u; break;
    case 0xfe: target->display_slow = value; break;
    case 0xff: target->display_present = value & 3u; break;
    }
}

static uint8_t display_monitor_read(const TwiTarget *target, uint8_t reg) {
    const Display *screen = &target->displays[target->display_select];
    if (reg < 128) return screen->pixels[target->page_select][reg];
    if (reg == 0xfb) return screen->on;
    return 0;
}

static void init_sensor(uint8_t *registers, uint8_t chip_id) {
    // Same calibration and raw reading as the RP2040 sensor fixture.
    const int32_t calibration[] = {27504, 26435, -1000, 36477, -10685, 3024,
                                   2855, 140, -7, 15500, -14600, 6000};
    for (unsigned i = 0; i < sizeof(calibration) / sizeof(calibration[0]); ++i) {
        const uint16_t value = (uint16_t)calibration[i];
        registers[0x88 + 2 * i] = (uint8_t)value;
        registers[0x89 + 2 * i] = (uint8_t)(value >> 8);
    }
    const uint8_t humidity[] = {0x6a, 0x01, 0, 0x14, 0x2e, 0x03, 30};
    const uint8_t sample[] = {0x65, 0x5a, 0xc0, 0x7e, 0xed, 0x00, 0x75, 0x30};
    memcpy(registers + 0xe1, humidity, sizeof(humidity));
    memcpy(registers + 0xf7, sample, sizeof(sample));
    registers[0xa1] = 75;
    registers[0xd0] = chip_id;
}

static uint8_t twi_control_read(avr_t *avr, avr_io_addr_t address, void *context) {
    TwiTarget *target = context;
    if (target->pending || target->stalled || avr->cycle < target->delayed_until) {
        return avr->data[address] & (uint8_t)~0x80u;
    }
    if (target->delayed_until) {
        target->delayed_until = 0;
        // simavr writes the read-hook result back to TWCR. Restore the
        // completed operation's TWINT once simulated stretching ends.
        return avr->data[address] | 0x80u;
    }
    return avr->data[address];
}

static void twi_control_write(avr_t *avr, avr_io_addr_t address, uint8_t value, void *context) {
    TwiTarget *target = context;
    // simavr 1.6 leaves TWINT visible before an asynchronous completion.
    // Mask it from the CPU until the state event for this step arrives.
    target->pending = (value & 0x94u) == 0x84u; // TWINT and TWEN, without TWSTO.
    target->control_write(avr, address, value, target->control_context);
}

static void twi_status(struct avr_irq_t *irq, uint32_t value, void *context) {
    (void)irq;
    TwiTarget *target = context;
    target->pending = 0;
    if (!target->awaiting_address_status) return;
    target->awaiting_address_status = 0;
    if (target->address == 0x52) {
        value = 0x38; // Inject arbitration loss for this fixture address.
    } else if (value == 0x28 || value == 0x30) {
        // simavr 1.6 reports DATA_ACK/NACK for SLA+W. Convert only that
        // address-phase event to the real AVR's SLA+W status codes.
        value -= 0x10;
    }
    target->avr->data[0xb9] = (target->avr->data[0xb9] & 7u) | (uint8_t)value;
}

static void twi_out(struct avr_irq_t *irq, uint32_t value, void *context) {
    (void)irq;
    TwiTarget *target = context;
    avr_twi_msg_irq_t message = { .u.v = value };
    uint8_t flags = message.u.twi.msg;
    uint8_t address = message.u.twi.addr;
    if (flags & TWI_COND_STOP) {
        if (target->address == 0x52) {
            fprintf(stderr, "AVR TWI issued STOP after losing arbitration\n");
            stopped = 1;
        }
        if (target->address == 0x54) target->reg = 0;
        if ((target->address == 0x3c || target->address == 0x3d) && target->packet_len
            && !display_packet(&target->displays[target->address & 1u], target->packet,
                               target->packet_len)) {
            fprintf(stderr, "Invalid SSD1306 packet or incomplete frame\n");
            stopped = 1;
        }
        target->stalled = 0;
        target->delayed_until = 0;
        target->address = 0;
    }
    if (flags & TWI_COND_START) {
        target->address = address >> 1;
        target->select_register = 1;
        target->read_index = 0;
        target->awaiting_address_status = 1;
        target->stalled = target->address == 0x51;
        if (target->address == 0x3c || target->address == 0x3d) {
            target->packet_len = 0;
            if (!(address & 1u) && (target->display_present & (1u << (target->address & 1u)))) {
                if (target->display_slow) {
                    target->delayed_until = target->avr->cycle + target->avr->frequency / 200u;
                }
                avr_raise_irq(target->input, avr_twi_irq_msg(TWI_COND_ACK, address, 1));
            }
        }
        if (target->address == 0x50 || target->address == 0x54 || target->address == 0x55
            || target->address == 0x76 || target->address == 0x77 || target->address == 0x3e) {
            avr_raise_irq(target->input, avr_twi_irq_msg(TWI_COND_ACK, address, 1));
        }
    }
    if (target->address == 0x3c || target->address == 0x3d) {
        if ((flags & TWI_COND_WRITE) && target->packet_len < sizeof(target->packet)) {
            target->packet[target->packet_len++] = message.u.twi.data;
            avr_raise_irq(target->input, avr_twi_irq_msg(TWI_COND_ACK, address, 1));
        }
        return;
    }
    const int is_monitor = target->address == 0x3e;
    const int is_sensor = target->address == 0x76 || target->address == 0x77;
    if (!is_monitor && !is_sensor && target->address != 0x50 && target->address != 0x54) return;
    const unsigned sensor = target->address & 1u;
    uint8_t *registers = is_sensor ? target->sensors[sensor] : target->registers;
    if (flags & TWI_COND_WRITE) {
        if (target->select_register) {
            target->reg = message.u.twi.data;
            target->select_register = 0;
        } else {
            const uint8_t reg = target->reg++;
            const uint8_t data = message.u.twi.data;
            if (is_monitor) display_monitor_write(target, reg, data);
            else registers[reg] = data;
            if (is_sensor && registers[0xd0] == 0x60 && reg == 0xf4) {
                if (data == 0x25) {
                    if (registers[0xf2] != 1 || registers[0xf5] != 0) {
                        fprintf(stderr, "BME280 forced mode used without expected configuration\n");
                        stopped = 1;
                        return;
                    }
                    target->triggered[sensor] = 1;
                    target->conversion_end[sensor] = target->avr->cycle
                        + (target->avr->frequency / 10000u) * 93u;
                } else if (data == 0) {
                    target->triggered[sensor] = 0;
                }
            }
        }
        avr_raise_irq(target->input, avr_twi_irq_msg(TWI_COND_ACK, address, 1));
    }
    if (flags & TWI_COND_READ) {
        if (target->address == 0x54) {
            uint8_t expected_ack = target->read_index++ == 0;
            if (!!(flags & TWI_COND_ACK) != expected_ack) {
                fprintf(stderr, "AVR TWI receiver did not NACK the final byte\n");
                stopped = 1;
                return;
            }
        }
        const uint8_t reg = target->reg++;
        uint8_t data = is_monitor ? display_monitor_read(target, reg) : registers[reg];
        if (is_sensor && registers[0xd0] == 0x60) {
            const int busy = target->avr->cycle < target->conversion_end[sensor];
            if (reg == 0xf3 && busy) data |= 8;
            if (reg >= 0xf7 && (!target->triggered[sensor] || busy)) {
                fprintf(stderr, "BME280 result read before conversion completed\n");
                stopped = 1;
                return;
            }
        }
        avr_raise_irq(target->input, avr_twi_irq_msg(TWI_COND_READ, address, data));
    }
}

static int load_flash(avr_t *avr, const char *image, const char *persistence) {
    FILE *saved = fopen(persistence, "rb");
    if (saved) {
        size_t bytes = fread(avr->flash, 1, avr->flashend + 1, saved);
        avr_eeprom_desc_t eeprom = { .size = 32 };
        uint8_t data[32];
        eeprom.ee = data;
        size_t eeprom_bytes = fread(data, 1, sizeof(data), saved);
        fclose(saved);
        if (bytes != avr->flashend + 1 || eeprom_bytes != sizeof(data)) return -1;
        avr_ioctl(avr, AVR_IOCTL_EEPROM_SET, &eeprom);
        return 0;
    }
    if (errno != ENOENT) return -1;
    ihex_chunk_p chunks;
    int count = read_ihex_chunks(image, &chunks);
    if (count < 1) return -1;
    for (int i = 0; i < count; ++i) {
        if (chunks[i].baseaddr >= avr->flashend + 1
            || chunks[i].size > avr->flashend + 1 - chunks[i].baseaddr) {
            free_ihex_chunks(chunks);
            return -1;
        }
        avr_loadcode(avr, chunks[i].data, chunks[i].size, chunks[i].baseaddr);
    }
    free_ihex_chunks(chunks);
    return 0;
}

static int fuse_fixture_override(const char *variable, uint8_t *setting) {
    const char *input = getenv(variable);
    if (!input) return 1;
    char *end;
    const unsigned long value = strtoul(input, &end, 16);
    if (end == input || *end || value > 0xffu) return 0;
    *setting = (uint8_t)value;
    return 1;
}

int main(int argc, char **argv) {
    if (argc != 5 && argc != 8) return 2;
    avr_t *avr = avr_make_mcu_by_name(argv[4]);
    if (!avr || avr_init(avr)) return 3;
    StackMeter meter = {0};
    if (argc == 8) {
        unsigned long values[3];
        for (int i = 0; i < 3; ++i) {
            char *end;
            values[i] = strtoul(argv[5 + i], &end, 16);
            if (!values[i] || *end || values[i] > avr->ramend) return 2;
        }
        if (values[0] + 2 * values[1] > values[2]) return 2;
        meter.app_begin = values[0];
        meter.app_bytes = values[1];
        meter.kernel_begin = values[2];
    }
    avr->frequency = 16000000;
    avr->vcc = 5000;
    avr->avcc = 5000;
    avr->aref = 5000;
    avr_irq_t *adc = avr_io_getirq(avr, AVR_IOCTL_ADC_GETIRQ, ADC_IRQ_ADC0);
    if (adc) avr_raise_irq(adc, 2500);
    if (load_flash(avr, argv[1], argv[2])) return 4;
    uint32_t flags = 0;
    avr_ioctl(avr, AVR_IOCTL_UART_SET_FLAGS('0'), &flags);
    avr_irq_t *uart = avr_io_getirq(avr, AVR_IOCTL_UART_GETIRQ('0'), UART_IRQ_INPUT);
    if (!uart) return 5;
    avr_irq_t *spi = avr_io_getirq(avr, AVR_IOCTL_SPI_GETIRQ(0), SPI_IRQ_INPUT);
    if (!spi) spi = avr_io_getirq(avr, AVR_IOCTL_SPI_GETIRQ('0'), SPI_IRQ_INPUT);
    if (!spi) return 5;
    const int nano = !strcmp(argv[4], "atmega328p");
    // These are synthetic inputs to the read-only diagnostics test.
    avr->fuse[1] = nano ? 0xde : 0x99;
    avr->lockbits = nano ? 0xef : 0xd6;
    if (!fuse_fixture_override("NRIOS_SIM_AVR_FUSE_HIGH", &avr->fuse[1])
        || !fuse_fixture_override("NRIOS_SIM_AVR_LOCK_BITS", &avr->lockbits)) return 2;
    // simavr does not select the BOOTRST reset address itself.
    if (!(avr->fuse[1] & 1u)) {
        const uint8_t boot_size = (avr->fuse[1] >> 1) & 3u;
        const uint16_t boot_bytes = (nano ? 4096u : 8192u) >> boot_size;
        avr->reset_pc = avr->flashend + 1u - boot_bytes;
        avr->pc = avr->reset_pc;
    }
    SpiTarget target = {avr, spi, nano ? 0x04 : 0x01, nano ? 0x2c : 0x07, 0};
    avr_irq_register_notify(spi + SPI_IRQ_OUTPUT, spi_tx, &target);
    avr_irq_t *twi = avr_io_getirq(avr, AVR_IOCTL_TWI_GETIRQ(0), TWI_IRQ_INPUT);
    if (!twi) twi = avr_io_getirq(avr, AVR_IOCTL_TWI_GETIRQ('0'), TWI_IRQ_INPUT);
    if (!twi) return 5;
    TwiTarget i2c = { .avr = avr, .input = twi, .display_present = 3 };
    for (unsigned i = 0; i < sizeof(i2c.registers); ++i) i2c.registers[i] = (uint8_t)i;
    init_sensor(i2c.sensors[0], 0x60);
    init_sensor(i2c.sensors[1], 0x58);
    const avr_io_addr_t twcr = 0xbc; // TWCR on both AVR models.
    i2c.control_write = avr->io[AVR_DATA_TO_IO(twcr)].w.c;
    i2c.control_context = avr->io[AVR_DATA_TO_IO(twcr)].w.param;
    if (!i2c.control_write) return 5;
    avr->io[AVR_DATA_TO_IO(twcr)].w.c = twi_control_write;
    avr->io[AVR_DATA_TO_IO(twcr)].w.param = &i2c;
    avr_register_io_read(avr, twcr, twi_control_read, &i2c);
    avr_irq_set_flags(twi + TWI_IRQ_STATUS, avr_irq_get_flags(twi + TWI_IRQ_STATUS) & ~IRQ_FLAG_FILTERED);
    avr_irq_register_notify(twi + TWI_IRQ_STATUS, twi_status, &i2c);
    avr_irq_register_notify(twi + TWI_IRQ_OUTPUT, twi_out, &i2c);
    avr_irq_register_notify(uart + UART_IRQ_OUTPUT, uart_tx, &target);
    avr_irq_register_notify(uart + UART_IRQ_OUT_XON, xon, 0);
    avr_irq_register_notify(uart + UART_IRQ_OUT_XOFF, xoff, 0);
    while (avr->cycle < avr->frequency / 100u) {
        uint32_t previous_pc = avr->pc;
        int state = run_instruction(avr);
        if (state == cpu_Done || state == cpu_Crashed) return 9;
        if (meter.app_bytes) measure_stack(&meter, avr, previous_pc);
    }
    signal(SIGTERM, stop);
    signal(SIGINT, stop);
    struct sockaddr_in local = { .sin_family = AF_INET, .sin_addr.s_addr = htonl(INADDR_LOOPBACK),
                                 .sin_port = htons((uint16_t)strtoul(argv[3], 0, 10)) };
    int listener = socket(AF_INET, SOCK_STREAM, 0);
    if (listener < 0 || bind(listener, (const struct sockaddr *)&local, sizeof(local)) || listen(listener, 1)) return 6;
    client = accept(listener, 0, 0);
    close(listener);
    if (client < 0 || fcntl(client, F_SETFL, O_NONBLOCK)) return 7;
    while (!stopped) {
        if (!paused) {
            uint8_t byte;
            ssize_t count = recv(client, &byte, 1, 0);
            if (count > 0) avr_raise_irq(uart, byte);
            else if (!count) break;
            else if (errno != EAGAIN && errno != EWOULDBLOCK && errno != EINTR) return 8;
        }
        uint32_t previous_pc = avr->pc;
        int state = run_instruction(avr);
        if (state == cpu_Done || state == cpu_Crashed) {
            fprintf(stderr, "AVR stopped in state %d at PC 0x%x\n", state, avr->pc);
            return 9;
        }
        if (meter.app_bytes) measure_stack(&meter, avr, previous_pc);
    }
    if (meter.app_bytes) {
        fprintf(stderr, "AVR stack %u %u %u %u %u\n", (unsigned)meter.peak[0],
                (unsigned)meter.peak[1], (unsigned)meter.peak[2],
                (unsigned)(avr->ramend + 1u - meter.kernel_begin), meter.invalid_samples);
    }
    close(client);
    FILE *saved = fopen(argv[2], "wb");
    if (!saved) return 10;
    size_t written = fwrite(avr->flash, 1, avr->flashend + 1, saved);
    avr_eeprom_desc_t eeprom = { .size = 32 };
    uint8_t data[32];
    eeprom.ee = data;
    avr_ioctl(avr, AVR_IOCTL_EEPROM_GET, &eeprom);
    size_t config_bytes = fwrite(data, 1, sizeof(data), saved);
    if (fclose(saved) || written != avr->flashend + 1 || config_bytes != sizeof(data)) return 11;
    avr_terminate(avr);
    return 0;
}
