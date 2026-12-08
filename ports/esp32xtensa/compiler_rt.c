#include <stdint.h>

// These helpers keep 64-bit arithmetic in the kernel's call0 ABI
// without linking the windowed libgcc archive.
union Wide {
    uint64_t full;
    struct {
        uint32_t low;
        uint32_t high;
    } words;
};

uint64_t __ashldi3(uint64_t input, int shift)
{
    const union Wide value = { .full = input };
    union Wide result = {0};
    const unsigned bits = (unsigned)shift;
    if (bits == 0) {
        return input;
    }
    if (bits < 32) {
        result.words.high = (value.words.high << bits) | (value.words.low >> (32 - bits));
        result.words.low = value.words.low << bits;
    } else if (bits < 64) {
        result.words.high = value.words.low << (bits - 32);
    }
    return result.full;
}

static uint64_t divide_unsigned(uint64_t numerator, uint64_t divisor, uint64_t *remainder)
{
    uint64_t quotient = 0;
    uint64_t rest = 0;
    for (unsigned bit = 0; bit < 64; ++bit) {
        const uint64_t carry = rest >> 63;
        rest = (rest << 1) | (numerator >> 63);
        numerator <<= 1;
        quotient <<= 1;
        if (carry || rest >= divisor) {
            rest -= divisor;
            quotient |= 1;
        }
    }
    *remainder = rest;
    return quotient;
}

uint64_t __udivdi3(uint64_t numerator, uint64_t divisor)
{
    uint64_t remainder;
    return divide_unsigned(numerator, divisor, &remainder);
}

uint64_t __umoddi3(uint64_t numerator, uint64_t divisor)
{
    uint64_t remainder;
    divide_unsigned(numerator, divisor, &remainder);
    return remainder;
}

