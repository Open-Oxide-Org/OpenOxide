import { KeyRound } from 'lucide-react';
import phaseLogo from '../assets/brands/phase.svg';
import type { Brand } from '../components/shared/BrandIcon';

/** The logo of each vault provider type. */
export const VAULT_BRANDS = {
    HASHICORP: { src: 'https://thesvg.org/icons/vault/mono.svg', mono: true, fallback: KeyRound },
    DOPPLER: { slug: 'doppler', fallback: KeyRound },
    INFISICAL: { slug: 'infisical', dark: true, fallback: KeyRound },
    AWS: { slug: 'aws-aws-secrets-manager', fallback: KeyRound },
    AWS_PARAMETER_STORE: { slug: 'aws-res-aws-systems-manager-parameter-store', fallback: KeyRound },
    AZURE: { slug: 'azure-key-vaults', fallback: KeyRound },
    SCALEWAY: { slug: 'scaleway', mono: true, fallback: KeyRound },
    PHASE: { src: phaseLogo, mono: true, fallback: KeyRound },
} satisfies Record<string, Brand>;

export const vaultBrand = (type: string): Brand =>
    (VAULT_BRANDS as Record<string, Brand>)[type.toUpperCase()] ?? { fallback: KeyRound };
