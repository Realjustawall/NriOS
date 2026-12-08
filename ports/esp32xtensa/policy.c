#include "codec.h"
#include "journal.h"
#include "vendor/monocypher/monocypher-ed25519.h"

static uint8_t release_key[32];
static bool release_key_valid;

static uint8_t hex_digit(char input)
{
    if (input >= '0' && input <= '9') {
        return (uint8_t)(input - '0');
    }
    if (input >= 'a' && input <= 'f') {
        return (uint8_t)(input - 'a' + 10);
    }
    return 0xff;
}

static bool canonical_y(const uint8_t point[32])
{
    // The compressed encoding stores the sign in bit 255 and requires y < 2^255 - 19.
    for (unsigned index = 32; index > 0; --index) {
        const unsigned at = index - 1;
        const uint8_t bound = at == 31 ? 0x7f : at == 0 ? 0xed : 0xff;
        const uint8_t byte = at == 31 ? point[at] & 0x7f : point[at];
        if (byte != bound) {
            return byte < bound;
        }
    }
    return false;
}

static bool nontrivial_point(const uint8_t point[32])
{
    if (!canonical_y(point)) {
        return false;
    }
    uint8_t montgomery[32], result[32];
    static const uint8_t scalar[32] = {0};
    crypto_eddsa_to_x25519(montgomery, point);
    // X25519 clamps this fixed scalar to a multiple of the cofactor. All
    // low-order points therefore yield zero, including identity.
    crypto_x25519(result, scalar, montgomery);
    return crypto_verify32(result, scalar) != 0;
}

void nrios_policy_init(void)
{
    static const char key_hex[] = NRIOS_ED25519_PUBKEY_HEX;
    _Static_assert(sizeof(key_hex) == 65, "a 32-byte Ed25519 public key is required");
    for (unsigned index = 0; index < sizeof(release_key); ++index) {
        const uint8_t upper = hex_digit(key_hex[index * 2]);
        const uint8_t lower = hex_digit(key_hex[index * 2 + 1]);
        if (upper > 15 || lower > 15) {
            return;
        }
        release_key[index] = (uint8_t)(upper << 4 | lower);
    }
    release_key_valid = nontrivial_point(release_key);
}

bool nrios_policy_verify(const uint8_t *wire, size_t count)
{
    if (!release_key_valid || count <= NRIOS_ENVELOPE_HEADER ||
        count > NRIOS_PACKAGE_LIMIT || le32(wire) != 0x3253524e || !nontrivial_point(wire + 4)) { // NRS2
        return false;
    }
    return crypto_ed25519_check(wire + 4, release_key, nrios_package_body(wire),
                                count - NRIOS_ENVELOPE_HEADER) == 0;
}
