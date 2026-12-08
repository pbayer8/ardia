import { pageTrips } from "./exitClear";

const trips = pageTrips();

export const whileAwayForPage = trips.during;

export const awayForPage = trips.away;
