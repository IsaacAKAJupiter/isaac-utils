/** Casting isn't made for other systems. */
export const canCast = /Windows|Linux/.test(navigator.userAgent);

/** Taking a picture of the screen isn't made for others either. */
export const canSeeScreen = canCast;
