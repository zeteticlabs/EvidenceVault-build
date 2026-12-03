/** Small line icons drawn in currentColor. All are decorative (aria-hidden). */

type P = { size?: number };

/** The app's mark: a safe door with hinges and a wheel handle. */
export function VaultMark({ size = 18 }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" aria-hidden="true">
      <rect x="3" y="2.5" width="14.5" height="14" rx="2" />
      <path d="M1.8 5.5v2M1.8 11.5v2" strokeWidth="2" />
      <circle cx="10.5" cy="9.5" r="2.2" />
      <path d="M10.5 5v2.3M10.5 11.7V14M6 9.5h2.3M12.7 9.5H15" />
      <path d="M5.5 16.5v1.5M15 16.5v1.5" />
    </svg>
  );
}

export function LockIcon({ size = 14 }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
      <rect x="3" y="7" width="10" height="7.5" rx="1.5" />
      <path d="M5.2 7V5a2.8 2.8 0 0 1 5.6 0v2" />
    </svg>
  );
}

/** "Stays on this computer": a screen with a house-like roof. */
export function ComputerIcon({ size = 18 }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.6" aria-hidden="true">
      <rect x="2.5" y="3" width="15" height="10.5" rx="1.5" />
      <path d="M7 17h6M10 13.5V17" />
    </svg>
  );
}

/** "Only reads": an open book. */
export function ReadIcon({ size = 18 }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.6" aria-hidden="true">
      <path d="M10 5.5C8.5 4.2 6 3.8 3 4v11c3-.2 5.5.2 7 1.5 1.5-1.3 4-1.7 7-1.5V4c-3-.2-5.5.2-7 1.5Z" />
      <path d="M10 5.5v11" />
    </svg>
  );
}

/** "Your own phone only": a phone with a person. */
export function OwnPhoneIcon({ size = 18 }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.6" aria-hidden="true">
      <rect x="5" y="1.8" width="10" height="16.4" rx="2" />
      <circle cx="10" cy="8" r="2" />
      <path d="M7 13.2c.6-1.5 1.7-2.2 3-2.2s2.4.7 3 2.2" />
    </svg>
  );
}

export function DocIcon({ size = 18 }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
      <path d="M5 2h7l4 4v12H5z" />
      <path d="M12 2v4h4M7.5 10h6M7.5 13h6" />
    </svg>
  );
}

export function CheckIcon({ size = 14 }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden="true">
      <path d="M3 8.5 6.5 12 13 4.5" />
    </svg>
  );
}

export function CloseIcon({ size = 14 }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.8" aria-hidden="true">
      <path d="M3.5 3.5l9 9M12.5 3.5l-9 9" />
    </svg>
  );
}

export function PhoneIcon({ size = 18 }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 18" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
      <rect x="3.5" y="1" width="9" height="16" rx="2" />
      <line x1="6.5" y1="14" x2="9.5" y2="14" />
    </svg>
  );
}

export function FolderIcon({ size = 18 }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
      <path d="M2.5 5.5a1.5 1.5 0 0 1 1.5-1.5h3.6l1.8 2H16a1.5 1.5 0 0 1 1.5 1.5v7.5A1.5 1.5 0 0 1 16 16.5H4A1.5 1.5 0 0 1 2.5 15z" />
    </svg>
  );
}
