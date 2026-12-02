/** The only field a sidebar lookup needs from a projected row. */
export interface SidebarRowRef {
  room_id: string;
}

/**
 * The lanes one Rust-projected `SidebarModel` row can appear in: the
 * unsectioned scope lists plus the visible sections.
 *
 * A room can render from any lane (Home, a Space, People/DMs, favourites, low
 * priority), so a lookup has to search all of them; otherwise two surfaces
 * could disagree about one room.
 */
export interface SidebarRowLists<Row extends SidebarRowRef = SidebarRowRef> {
  space_rooms: readonly Row[];
  global_dms: readonly Row[];
  not_joined_space_rooms: readonly Row[];
  sections?: {
    favourites: readonly Row[];
    rooms: readonly Row[];
    people: readonly Row[];
    low_priority: readonly Row[];
    not_joined: readonly Row[];
  };
}

/** The projected row of one room across every sidebar lane. */
export function sidebarRow<Row extends SidebarRowRef>(
  sidebar: SidebarRowLists<Row>,
  roomId: string
): Row | null {
  const row = [
    ...sidebar.space_rooms,
    ...sidebar.global_dms,
    ...sidebar.not_joined_space_rooms,
    ...(sidebar.sections?.favourites ?? []),
    ...(sidebar.sections?.rooms ?? []),
    ...(sidebar.sections?.people ?? []),
    ...(sidebar.sections?.low_priority ?? []),
    ...(sidebar.sections?.not_joined ?? [])
  ].find((item) => item.room_id === roomId);
  return row ?? null;
}
