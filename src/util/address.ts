/** Returns an IPv4 address, with a port if it has one, or null if it isn't one. */
export function parseAddress(typed: string) {
    const address = typed.trim();
    const [, ip, port] =
        /^(\d{1,3}(?:\.\d{1,3}){3})(?::(\d{1,5}))?$/.exec(address) ?? [];
    const valid =
        ip &&
        ip.split('.').every((part) => +part <= 255) &&
        +(port ?? 1) >= 1 &&
        +(port ?? 1) <= 65535;
    return valid ? address : null;
}
