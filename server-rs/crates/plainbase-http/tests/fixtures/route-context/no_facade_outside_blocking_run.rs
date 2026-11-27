use plainbase_http::{Admitted, RouteState};

fn outside_hop(state: &RouteState) {
    let _ = state.read();
    let _ = state.mutate();
    let _ = state.proposals();
    let _ = state.discussions();
    let _ = state.blocking().read();
    let _ = state.blocking().services;
}

async fn return_from_hop(state: &RouteState, ticket: &Admitted) {
    let _ = state.blocking().run(ticket, |services| services.read()).await;
}

fn main() {}
