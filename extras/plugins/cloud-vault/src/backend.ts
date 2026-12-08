import { fromBase64, toBase64 } from "./bytes.ts";

export type HashName = "SHA-1" | "SHA-256" | "SHA-512";

export type CryptoBackend = {
  random(length: number): Promise<Uint8Array>;
  pbkdf2(password: Uint8Array, salt: Uint8Array, iterations: number, length: number): Promise<Uint8Array>;
  hkdf(ikm: Uint8Array, salt: Uint8Array, info: Uint8Array, length: number): Promise<Uint8Array>;
  seal(key: Uint8Array, iv: Uint8Array, plaintext: Uint8Array, aad: Uint8Array): Promise<Uint8Array>;
  open(key: Uint8Array, iv: Uint8Array, ciphertext: Uint8Array, aad: Uint8Array): Promise<Uint8Array>;
  hmac(hash: HashName, key: Uint8Array, data: Uint8Array): Promise<Uint8Array>;
};

export type CryptoCall = (op: string, args: Record<string, unknown>) => Promise<unknown>;

async function bytesFrom(call: CryptoCall, op: string, args: Record<string, unknown>): Promise<Uint8Array> {
  const answer = await call(op, args);
  if (typeof answer !== "string") throw new Error(`crypto ${op} returned no data`);
  return fromBase64(answer);
}

export function rpcBackend(call: CryptoCall): CryptoBackend {
  return {
    random: (length) => bytesFrom(call, "random", { length }),
    pbkdf2: (password, salt, iterations, length) =>
      bytesFrom(call, "pbkdf2", { password: toBase64(password), salt: toBase64(salt), iterations, length }),
    hkdf: (ikm, salt, info, length) =>
      bytesFrom(call, "hkdf", { ikm: toBase64(ikm), salt: toBase64(salt), info: toBase64(info), length }),
    seal: (key, iv, plaintext, aad) =>
      bytesFrom(call, "seal", { key: toBase64(key), iv: toBase64(iv), plaintext: toBase64(plaintext), aad: toBase64(aad) }),
    open: (key, iv, ciphertext, aad) =>
      bytesFrom(call, "open", { key: toBase64(key), iv: toBase64(iv), ciphertext: toBase64(ciphertext), aad: toBase64(aad) }),
    hmac: (hash, key, data) => bytesFrom(call, "hmac", { hash, key: toBase64(key), data: toBase64(data) }),
  };
}
