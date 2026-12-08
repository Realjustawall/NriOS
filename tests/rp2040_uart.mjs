import { readFileSync } from 'node:fs';
import { createServer } from 'node:net';

// rp2040js executes Cortex-M0+ Thumb instructions and models PL011 UART0.
// Its SSI does not model flash programming. This bridge loads only the
// volatile firmware build and starts it at the vector table, after boot2.
const [emulator, image, bootrom] = process.argv.slice(2);
const { RP2040, RPI2C, I2CMode } = await import(emulator);
const rp = new RP2040();
const romSource = readFileSync(bootrom, 'utf8');
const words = romSource.match(/new Uint32Array\(\[([\s\S]*?)\]\)/)?.[1]?.match(/0x[0-9a-f]{8}/gi);
if (words?.length !== 4096) throw new Error('Expected the 16 KiB RP2040 B1 boot ROM word array');
rp.loadBootrom(Uint32Array.from(words, (word) => Number.parseInt(word, 16)));
rp.logger = { error() {}, warn() {}, info() {}, debug() {} };
rp.flash.set(readFileSync(image));
const vectors = 0x10000100;
rp.core.SP = rp.readUint32(vectors);
rp.core.PC = rp.readUint32(vectors + 4) & ~1;
rp.writeUint32(0xe000ed08, vectors);

rp.adc.channelValues[0] = 1234;
// Register target at 0x50, environmental sensors at 0x76/0x77, a
// stalled address at 0x51, and arbitration loss at 0x52.
function environmentalSensor(chipId) {
  const data = Buffer.alloc(256);
  const tp = [27504, 26435, -1000, 36477, -10685, 3024, 2855, 140, -7, 15500, -14600, 6000];
  tp.forEach((value, index) => data.writeUInt16LE(value & 0xffff, 0x88 + 2 * index));
  data[0xa1] = 75;
  data.set([0x6a, 0x01, 0, 0x14, 0x2e, 0x03, 30], 0xe1);
  data.writeUIntBE(415148 << 4, 0xf7, 3);
  data.writeUIntBE(519888 << 4, 0xfa, 3);
  data.writeUInt16BE(30000, 0xfd);
  data[0xd0] = chipId;
  return { data, register: 0, expires: 0, triggered: false };
}
const targets = new Map([
  [0x50, { data: Uint8Array.from({ length: 256 }, (_, index) => index), register: 0 }],
  [0x76, environmentalSensor(0x60)],
  [0x77, environmentalSensor(0x58)],
]);
// The SSD1306 is write-only. A separate test-only register fixture exposes
// its last two committed text pages for verification over the UART bridge.
const monitor = { data: Buffer.alloc(256), register: 0 };
targets.set(0x3e, monitor);
const screens = new Map([
  [0x3c, { buffer: Buffer.alloc(1024), written: new Uint16Array(8), present: true }],
  [0x3d, { buffer: Buffer.alloc(1024), written: new Uint16Array(8), present: false }],
]);
function displayPacket(screen, packet) {
  const [control, command, ...args] = packet;
  if (control === 0x40) {
    if (screen.on || screen.page === undefined || screen.written[screen.page] + packet.length - 1 > 128) {
      throw new Error('Invalid SSD1306 pixel range');
    }
    screen.buffer.set(packet.slice(1), screen.page * 128 + screen.written[screen.page]);
    screen.written[screen.page] += packet.length - 1;
  } else if (control !== 0x00) {
    throw new Error('Invalid SSD1306 control byte');
  } else if (command === 0xae) {
    if (!args.includes(0x02) || !args.includes(0x3f)) {
      throw new Error('Expected SSD1306 64-row page addressing configuration');
    }
    screen.written.fill(0);
    screen.on = false;
    screen.page = undefined;
  } else if (command >= 0xb0 && command <= 0xb7) {
    if (args[0] !== 0x00 || args[1] !== 0x10) throw new Error('Expected SSD1306 column zero');
    screen.page = command - 0xb0;
  } else if (command === 0xaf) {
    if (screen.written.some((count) => count !== 128)) {
      throw new Error('SSD1306 switched on before the full frame was written');
    }
    screen.on = true;
    screen.buffer.copy(monitor.data, 0, 256, 384);
    screen.buffer.copy(monitor.data, 128, 512, 640);
  }
}

function attachI2cTargets(bus) {
  let indexPending = false;
  let target;
  let screen;
  let packet;
  bus.onConnect = (address, mode) => {
    if (address === 0x51) return;
    if (address === 0x52) {
      bus.arbitrationLost();
      return;
    }
    screen = screens.get(address);
    packet = undefined;
    if (screen) {
      const connected = screen.present && mode === I2CMode.Write;
      screen.present = true;
      if (connected) packet = [];
      if (connected && monitor.data[255]) {
        rp.clock.createAlarm(() => bus.completeConnect(true)).schedule(4_000_000);
      } else {
        bus.completeConnect(connected);
      }
      return;
    }
    target = targets.get(address);
    indexPending = mode === I2CMode.Write;
    bus.completeConnect(Boolean(target));
  };
  bus.onWriteByte = (byte) => {
    if (packet) {
      packet.push(byte);
      bus.completeWrite(true);
      return;
    }
    if (indexPending) {
      target.register = byte;
      indexPending = false;
    } else {
      target.data[target.register] = byte;
      if (target.data[0xd0] === 0x60 && target.register === 0xf4) {
        if (byte === 0x25) {
          if (target.data[0xf2] !== 1 || target.data[0xf5] !== 0) {
            throw new Error('BME280 forced mode used without expected configuration');
          }
          target.triggered = true;
          target.expires = rp.clock.micros + 9300;
        } else if (byte === 0) {
          target.triggered = false;
        }
      }
      target.register = (target.register + 1) & 0xff;
    }
    bus.completeWrite(true);
  };
  bus.onStop = () => {
    if (screen && packet) displayPacket(screen, packet);
    packet = undefined;
    bus.completeStop();
  };
  bus.onReadByte = () => {
    const index = target.register;
    let byte = target.data[index];
    if (target.data[0xd0] === 0x60) {
      if (index === 0xf3 && rp.clock.micros < target.expires) byte |= 8;
      if (index >= 0xf7 && (!target.triggered || rp.clock.micros < target.expires)) {
        throw new Error('BME280 conversion was read before it completed');
      }
    }
    target.register = (index + 1) & 0xff;
    bus.completeRead(byte);
  };
}
attachI2cTargets(rp.i2c[0]);

function attachSpiTarget(bus) {
  bus.onTransmit = (byte) => {
    if (!(rp.sio.gpioOutputEnable & (1 << 9)) || (rp.sio.gpioValue & (1 << 9))) {
      throw new Error('SPI transfer without chip select driven low');
    }
    if (!bus.enabled || bus.dataBits !== 8) throw new Error('Invalid SPI controller configuration');
    const mode = ((bus.control0 >>> 5) & 2) | ((bus.control0 >>> 7) & 1);
    if (mode === 0 && byte === 0xee) return; // Hold the modeled controller busy.
    bus.completeTransmit(byte ^ 0xa5 ^ mode);
  };
}
attachSpiTarget(rp.spi[1]);

// rp2040js records RESETS writes but omits their effect on I2C0 and SPI1.
const resets = rp.peripherals[0x4000c];
const writeReset = resets.writeUint32.bind(resets);
resets.writeUint32 = (offset, value) => {
  if (offset === 0 && (value & (1 << 3)) && !(resets.reset & (1 << 3))) {
    const bus = new RPI2C(rp, 'I2C0', rp.i2c[0].irq);
    rp.i2c[0] = rp.peripherals[0x40044] = bus;
    attachI2cTargets(bus);
  }
  if (offset === 0 && (value & (1 << 17)) && !(resets.reset & (1 << 17))) {
    const prior = rp.spi[1];
    if (prior.enabled && !(rp.sio.gpioValue & (1 << 9))) {
      throw new Error('SPI reset with chip select still asserted');
    }
    const bus = new prior.constructor(rp, 'SPI1', prior.irq, prior.dreq);
    rp.spi[1] = rp.peripherals[0x40040] = bus;
    attachSpiTarget(bus);
  }
  writeReset(offset, value);
};
const uart = rp.uart[0];
// The bridge feeds fault-free UART bytes. This emulator version omits
// PL011 RSR, whose generic read value otherwise reports a phantom overrun.
const uartRead = uart.readUint32.bind(uart);
uart.readUint32 = (offset) => offset === 4 ? 0 : uartRead(offset);
let peer;
let pending = Buffer.alloc(0);
let pendingAt = 0;
const tx = [];

const server = createServer((socket) => {
  if (peer) {
    socket.end();
    return;
  }
  peer = socket;
  peer.setNoDelay(true);
  peer.on('data', (chunk) => {
    pending = Buffer.concat([pending.subarray(pendingAt), chunk]);
    pendingAt = 0;
  });
  peer.on('error', () => socket.destroy());
  const detach = () => {
    if (peer !== socket) return;
    peer = undefined;
    pending = Buffer.alloc(0);
    pendingAt = 0;
    tx.length = 0;
  };
  peer.on('end', detach);
  peer.on('close', detach);
});
server.listen(0, '127.0.0.1', () => console.log(server.address().port));
uart.onByte = (byte) => { if (peer) tx.push(byte); };

// rp2040js exposes UDF to its debugger as a break callback. Route only
// the 16-bit UDF instruction through its Cortex-M exception entry.
let undefinedInstruction;
rp.onBreak = () => {
  const pc = (rp.core.PC - 2) & ~1;
  if ((rp.readUint16(pc) & 0xff00) === 0xde00) {
    undefinedInstruction = pc;
  }
};

function slice() {
  const quantum = 10000;
  for (let iteration = 0; iteration < quantum; iteration++) {
    if ((iteration & 15) === 0 && pendingAt < pending.length && uart.enabled && (uart.flags & 0x40) === 0) {
      uart.feedByte(pending[pendingAt++]);
    }
    const cycles = rp.core.executeInstruction();
    if (undefinedInstruction !== undefined) {
      rp.core.PC = undefinedInstruction;
      rp.core.exceptionEntry(3);
      undefinedInstruction = undefined;
    }
    rp.clock.tick(cycles * 8);
  }
  if (peer && tx.length) peer.write(Buffer.from(tx.splice(0)));
  setImmediate(slice);
}
slice();
