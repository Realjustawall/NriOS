    .section .text.fixture_value,"ax",@progbits
    .balign 4
    .global fixture_value
    .type fixture_value, @function
fixture_value:
    movi a2, 522
    ret
    .size fixture_value, . - fixture_value
