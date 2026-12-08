// Optional driver for the separately built GPL-licensed BekenEmulator.
// No ROM binary, network backend, or emulator source is bundled with NriOS.
#include "esp/esp_machine.h"
#include <cstdio>
#include <cstdlib>

int main(int argc, char **argv)
{
    if (argc != 2 && argc != 3) return 2;
    Bytes image;
    esp::FlashImage layout;
    std::string error;
    if (!read_file(argv[1], image) ||
        !esp::parse_flash(image, esp::CHIP_ESP8266, layout, &error)) {
        std::fprintf(stderr, "LX106 image: %s\n", error.c_str());
        return 2;
    }
    EspMachine device(esp::CHIP_ESP8266);
    if (!device.load(image, layout, false, &error)) {
        std::fprintf(stderr, "LX106 model: %s\n", error.c_str());
        return 2;
    }
    const Bytes initial_flash = device.flash();
    // Start the app directly, then pace binary input to exercise the UART RX
    // FIFO without assuming the model has an unbounded queue.
    for (unsigned i = 0; i < 2048; ++i) {
        if (device.step() != XTENSA_OK) {
            std::fprintf(stderr, "LX106 startup: %s PC=%08x\n", device.diagnostic().c_str(), device.cpu().pc());
            return 3;
        }
    }
    unsigned count = 0;
    for (int byte = std::getchar(); byte != EOF; byte = std::getchar()) {
        if (++count > 4096) return 2;
        device.receive_uart(0, Bytes(1, static_cast<u8>(byte)));
        for (unsigned i = 0; i < 1024; ++i) {
            if (device.step() != XTENSA_OK) {
                std::fprintf(stderr, "LX106 UART: %s PC=%08x\n", device.diagnostic().c_str(), device.cpu().pc());
                return 3;
            }
        }
    }
    for (unsigned i = 0; i < 8192; ++i) {
        if (device.step() != XTENSA_OK) {
            std::fprintf(stderr, "LX106 output: %s PC=%08x\n", device.diagnostic().c_str(), device.cpu().pc());
            return 3;
        }
    }
    if (argc == 3) {
        const Bytes &flash = device.flash();
        if (flash.size() != initial_flash.size() ||
            flash.compare(0, 0x80000, initial_flash, 0, 0x80000) ||
            flash.compare(0x84000, Bytes::npos, initial_flash, 0x84000, Bytes::npos)) {
            std::fprintf(stderr, "LX106 write outside dedicated test journal\n");
            return 5;
        }
        FILE *file = std::fopen(argv[2], "wb");
        if (!file) return 4;
        const bool ok = std::fwrite(flash.data(), 1, flash.size(), file) == flash.size();
        if (std::fclose(file) != 0 || !ok) return 4;
    } else if (device.flash() != initial_flash) {
        std::fprintf(stderr, "LX106 probe unexpectedly changed flash\n");
        return 5;
    }
    const std::string &wire = device.uart();
    return std::fwrite(wire.data(), 1, wire.size(), stdout) == wire.size() ? 0 : 4;
}
