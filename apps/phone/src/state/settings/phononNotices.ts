export type PhononNotices = {
  revision: string;
  version: string;
  crates: { name: string; version: string; license: string; source: string; texts: number[] }[];
  texts: { file: string; text: string }[];
};

export const PHONON_NOTICES: PhononNotices | null = null;
